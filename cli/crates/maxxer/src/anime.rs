//! Logo animé et ligne de chargement sur terminal interactif.

use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Largeur de la signature, marge comprise.
const LARGEUR: usize = 28;
pub(crate) const LIGNES: usize = 2;
pub(crate) const DERNIERE: usize = 22;
pub(crate) const PAUSE_MS: u64 = 25;
const NOM: &str = "M A X X E R";

type Rvb = [u8; 3];
const BLANC: Rvb = [240, 240, 242];
const OR: Rvb = [240, 176, 46];
const GRIS: Rvb = [120, 120, 130];
const NUIT: Rvb = [38, 38, 44];

fn melange(a: Rvb, b: Rvb, part: f32) -> Rvb {
    let p = part.clamp(0.0, 1.0);
    std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * p) as u8)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Couleur {
    Vrai,
    C256,
    Simple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reglage {
    pub(crate) couleur: Couleur,
    pub(crate) utf8: bool,
    pub(crate) animer: bool,
    pub(crate) logo: bool,
    pub(crate) chargement: bool,
}

/// Séquence de couleur. Sans 24 bits, la teinte connue la plus proche.
fn code(c: Couleur, [r, v, b]: Rvb) -> String {
    let dore = r > b.saturating_add(60);
    match c {
        Couleur::Vrai => format!("\x1b[38;2;{r};{v};{b}m"),
        Couleur::C256 if dore => "\x1b[38;5;214m".to_owned(),
        Couleur::C256 => format!("\x1b[38;5;{}m", 232 + u16::from(r) * 23 / 255),
        Couleur::Simple if dore => "\x1b[0;33m".to_owned(),
        Couleur::Simple if r > 180 => "\x1b[0;97m".to_owned(),
        Couleur::Simple => "\x1b[0;2m".to_owned(),
    }
}

/// Décision pure : `None` dès que toute couleur ou séquence est interdite.
pub(crate) fn evaluer(
    tty: bool,
    win: bool,
    lire: impl Fn(&str) -> Option<String>,
) -> Option<Reglage> {
    let var = |k| lire(k).filter(|v| !v.is_empty());
    let term = var("TERM").unwrap_or_default().to_ascii_lowercase();
    if !tty || lire("NO_COLOR").is_some() || lire("CI").is_some() || term == "dumb" {
        return None;
    }
    let ct = var("COLORTERM").unwrap_or_default();
    // La console Windows sait tout faire une fois les séquences activées ; TERM et LANG
    // y sont absents, et Rust lui parle directement en Unicode.
    let couleur = if win || ct.eq_ignore_ascii_case("truecolor") || ct.eq_ignore_ascii_case("24bit")
    {
        Couleur::Vrai
    } else if term.contains("256color") {
        Couleur::C256
    } else {
        Couleur::Simple
    };
    let loc = var("LC_ALL")
        .or_else(|| var("LC_CTYPE"))
        .or_else(|| var("LANG"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let utf8 = win || loc.contains("utf-8") || loc.contains("utf8");
    let cols: Option<usize> = var("COLUMNS").and_then(|v| v.parse().ok());
    let animer = !var("MAXXER_NO_ANIMATION").is_some_and(|v| v != "0");
    Some(Reglage {
        couleur,
        utf8,
        animer,
        logo: utf8 && cols.is_none_or(|c| c >= LARGEUR),
        chargement: animer && cols.is_none_or(|c| c >= 30),
    })
}

fn detecter(tty: bool) -> Option<Reglage> {
    if cfg!(test) {
        return None;
    }
    #[cfg(windows)]
    if tty && anstyle_query::windows::enable_ansi_colors() != Some(true) {
        return None; // Console trop ancienne, ou terminal qui n'en est pas une.
    }
    evaluer(tty, cfg!(windows), |k| {
        std::env::var_os(k).map(|v| v.to_string_lossy().into_owned())
    })
}

/// Rend une étape : la barre dorée descend pendant que le nom s'écrit, de l'or
/// à la couleur du terminal. Le curseur n'est jamais caché.
pub(crate) fn rendre_logo(couleur: Couleur, etape: usize) -> String {
    let t = (etape as f32 / DERNIERE as f32).min(1.0);
    let finie = etape >= DERNIERE;
    // Départ rapide, arrivée douce.
    let doux = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
    let adresse = format!("{}  usemaxxer.com", env!("CARGO_PKG_VERSION"));
    let mut out = String::with_capacity(1024);
    for (y, texte) in [NOM, &adresse].into_iter().enumerate() {
        let barre = if finie {
            1.0
        } else {
            doux(t * 1.6) * 2.0 - y as f32
        };
        out.push_str(&code(couleur, melange(NUIT, OR, barre)));
        out.push_str(if barre > 0.0 { "▌ " } else { "  " });
        for (x, ch) in texte.chars().enumerate() {
            // Une lumière passe de gauche à droite, la seconde ligne suit.
            let eclat = (doux(t - y as f32 * 0.12) * 1.35 - x as f32 / 24.0) / 0.3;
            if ch == ' ' || (eclat <= 0.0 && !finie) {
                out.push(' ');
                continue;
            }
            if y == 1 {
                let gris = if finie {
                    GRIS
                } else {
                    melange(NUIT, GRIS, eclat)
                };
                out.push_str(&code(couleur, gris));
            } else if finie || eclat >= 1.0 {
                // Couleur du terminal : lisible sur fond sombre comme sur fond clair.
                out.push_str("\x1b[0m");
            } else if eclat < 0.5 {
                out.push_str(&code(couleur, melange(NUIT, OR, eclat * 2.0)));
            } else {
                out.push_str(&code(couleur, melange(OR, BLANC, eclat * 2.0 - 1.0)));
            }
            if y == 0 {
                out.push_str("\x1b[1m");
            }
            out.push(ch);
        }
        out.push_str("\x1b[0m\n");
    }
    out
}

/// Affiche le logo animé (<= 600 ms) sur stdout si le terminal le permet.
pub(crate) fn afficher_logo() {
    let Some(r) = detecter(io::stdout().is_terminal()).filter(|r| r.logo) else {
        return;
    };
    let mut out = io::stdout().lock();
    let _ = writeln!(out);
    let debut = if r.animer { 0 } else { DERNIERE };
    for etape in debut..=DERNIERE {
        if etape > debut {
            let _ = write!(out, "\x1b[{LIGNES}A\r");
        }
        let _ = out
            .write_all(rendre_logo(r.couleur, etape).as_bytes())
            .and_then(|()| out.flush());
        if etape < DERNIERE {
            thread::sleep(Duration::from_millis(PAUSE_MS));
        }
    }
    let _ = writeln!(out).and_then(|()| out.flush());
}

const CASES: usize = 24;

/// Les deux barres d'un duel à l'étape `t` (0 à 1), à l'échelle du plus fort.
pub(crate) fn rendre_duel(r: Reglage, moi: u128, rival: &str, lui: u128, t: f32) -> String {
    let max = moi.max(lui).max(1);
    let nom: String = format!("@{rival}").chars().take(16).collect();
    let largeur = nom.chars().count().max(3);
    let (plein, vide) = match r.utf8 {
        true if cfg!(windows) => ('■', ' '),
        true => ('▰', '▱'),
        false => ('#', '.'),
    };
    let mut out = String::new();
    for (qui, total, gagne) in [("You", moi, moi > lui), (nom.as_str(), lui, lui > moi)] {
        // Un joueur actif a toujours au moins une case.
        let but = (total as f64 / max as f64 * CASES as f64).ceil() as f32;
        let n = ((but * t).round() as usize).min(CASES);
        let chiffre = crate::abrege((total as f64 * f64::from(t)) as u128);
        let chiffre = if t >= 1.0 {
            crate::abrege(total)
        } else {
            chiffre
        };
        out.push_str("\x1b[2K");
        out.push_str(if gagne && t >= 1.0 { "\x1b[1m" } else { "" });
        out.push_str(&format!("{qui:<largeur$}\x1b[0m "));
        out.push_str(&code(r.couleur, if gagne { OR } else { GRIS }));
        out.extend(std::iter::repeat_n(plein, n));
        out.push_str(&code(r.couleur, NUIT));
        out.extend(std::iter::repeat_n(vide, CASES - n));
        out.push_str(&format!("\x1b[0m {chiffre}\n"));
    }
    out
}

/// Les deux totaux montent ensemble (moins d'une seconde), sur un terminal seulement.
pub(crate) fn duel(moi: u128, rival: &str, lui: u128) {
    const ETAPES: usize = 28;
    let Some(r) = detecter(io::stdout().is_terminal()).filter(|r| r.logo) else {
        return;
    };
    let mut out = io::stdout().lock();
    let _ = writeln!(out);
    let debut = if r.animer { 0 } else { ETAPES };
    for etape in debut..=ETAPES {
        if etape > debut {
            thread::sleep(Duration::from_millis(PAUSE_MS));
            let _ = write!(out, "\x1b[2A\r");
        }
        let t = 1.0 - (1.0 - etape as f32 / ETAPES as f32).powi(3);
        let _ = out
            .write_all(rendre_duel(r, moi, rival, lui, t).as_bytes())
            .and_then(|()| out.flush());
    }
    let (couleur, verdict) = if moi > lui {
        (OR, "YOU WIN".to_owned())
    } else {
        (GRIS, format!("@{rival} WINS"))
    };
    let _ = writeln!(out, "\n{}\x1b[1m{verdict}\x1b[0m", code(r.couleur, couleur));
}

/// Garde RAII : affiche la ligne sur stderr après 150 ms et l'efface au drop.
pub(crate) struct Attente(Option<Sender<()>>, Option<JoinHandle<()>>);

impl Drop for Attente {
    fn drop(&mut self) {
        drop(self.0.take());
        if let Some(fil) = self.1.take() {
            let _ = fil.join();
        }
    }
}

pub(crate) fn demarrer<W: Write + Send + 'static>(
    mut out: W,
    texte: String,
    r: Reglage,
    delai: Duration,
) -> Attente {
    let (tx, rx) = mpsc::channel();
    let fil = thread::spawn(move || {
        let timeout = |d| matches!(rx.recv_timeout(d), Err(RecvTimeoutError::Timeout));
        if !timeout(delai) {
            return;
        }
        // Les polices de la console Windows n'ont pas toutes le bloc penché.
        let barre = match r.utf8 {
            true if cfg!(windows) => '■',
            true => '▰',
            false => '/',
        };
        for etape in 0u32.. {
            let mut ligne = String::from("\r\x1b[2K");
            for i in 0..3 {
                // Une vague douce parcourt les barres, une fois par seconde environ.
                let phase = (etape % 20) as f32 / 20.0 - i as f32 * 0.14;
                let eclat = (phase * std::f32::consts::TAU).sin() * 0.5 + 0.5;
                ligne.push_str(&code(r.couleur, melange([70, 62, 48], OR, eclat)));
                ligne.push(barre);
            }
            ligne.push_str("\x1b[0m ");
            ligne.push_str(&texte);
            let _ = out.write_all(ligne.as_bytes()).and_then(|()| out.flush());
            if !timeout(Duration::from_millis(50)) {
                break;
            }
        }
        let _ = out.write_all(b"\r\x1b[2K").and_then(|()| out.flush());
    });
    Attente(Some(tx), Some(fil))
}

/// Exécute `f` avec une ligne de chargement sur stderr après 150 ms.
pub(crate) fn avec<T>(libelle: &str, f: impl FnOnce() -> T) -> T {
    avec_si(true, libelle, f)
}

/// Variante conditionnelle (désactivée pour `sync --quiet`).
pub(crate) fn avec_si<T>(actif: bool, libelle: &str, f: impl FnOnce() -> T) -> T {
    let _garde = actif
        .then(|| detecter(io::stderr().is_terminal()))
        .flatten()
        .filter(|r| r.chargement)
        .map(|r| {
            demarrer(
                io::stderr(),
                libelle.to_owned(),
                r,
                Duration::from_millis(150),
            )
        });
    f()
}
