//! Types du contrat « envoi de relevés v1 » (`contracts/releve.v1.schema.json`).
//!
//! Aucun champ n'est une chaîne libre : chaque chaîne est une énumération ou un
//! nouveau type validé par le motif du schéma (INV-1). Une seule fonction,
//! [`serialiser`], produit les octets affichés par `inspect` et envoyés (AD-15).
//! Ce crate ne fait aucune entrée/sortie (AD-19).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

/// Plafond d'un compteur de tokens (`$defs/tokens`).
pub const MAX_TOKENS: u64 = 9_007_199_254_740_991;
/// Nombre maximal de relevés par envoi.
pub const MAX_RELEVES: usize = 64;
/// Nombre maximal d'empreintes par relevé.
pub const MAX_EMPREINTES: usize = 50_000;
/// Nombre maximal de versions d'outil par relevé.
pub const MAX_VERSIONS: usize = 16;
/// Nombre maximal de modèles par relevé.
pub const MAX_MODELES: usize = 32;

// ---------------------------------------------------------------------------
// Nouveaux types validés
// ---------------------------------------------------------------------------

/// Valeur refusée par un motif du schéma. Le message ne cite jamais la valeur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalide(pub &'static str);

impl fmt::Display for Invalide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Invalid value for {}", self.0)
    }
}

impl std::error::Error for Invalide {}

macro_rules! chaine_validee {
    ($(#[$doc:meta])* $nom:ident, $valide:expr, $libelle:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $nom(String);

        impl $nom {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $nom {
            type Error = Invalide;
            fn try_from(s: String) -> Result<Self, Invalide> {
                let valide: fn(&str) -> bool = $valide;
                if valide(&s) { Ok(Self(s)) } else { Err(Invalide($libelle)) }
            }
        }

        impl TryFrom<&str> for $nom {
            type Error = Invalide;
            fn try_from(s: &str) -> Result<Self, Invalide> {
                Self::try_from(s.to_owned())
            }
        }

        impl From<$nom> for String {
            fn from(v: $nom) -> String {
                v.0
            }
        }

        impl fmt::Display for $nom {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

fn chiffres(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

fn jour_valide(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    if !chiffres(&s[0..4], 4, 4) || !chiffres(&s[5..7], 2, 2) || !chiffres(&s[8..10], 2, 2) {
        return false;
    }
    let mois: u8 = s[5..7].parse().unwrap_or(0);
    let jour: u8 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&mois) && (1..=31).contains(&jour)
}

fn modele_valide(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphanumeric()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._:[]-".contains(c))
}

fn semver_valide(s: &str) -> bool {
    let (noyau, pre) = match s.split_once('-') {
        Some((n, p)) => (n, Some(p)),
        None => (s, None),
    };
    let parties: Vec<&str> = noyau.split('.').collect();
    if parties.len() != 3
        || !chiffres(parties[0], 1, 4)
        || !chiffres(parties[1], 1, 4)
        || !chiffres(parties[2], 1, 6)
    {
        return false;
    }
    match pre {
        None => true,
        Some(p) => {
            (1..=32).contains(&p.len())
                && p.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
        }
    }
}

fn plan_valide(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

fn resets_at_valide(s: &str) -> bool {
    // ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:00Z$
    let b = s.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            17 | 18 => *c == b'0',
            19 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

chaine_validee!(
    /// Jour UTC `AAAA-MM-JJ`.
    Jour,
    jour_valide,
    "day"
);
chaine_validee!(
    /// Identifiant de modèle tel qu'écrit par l'outil, motif strict.
    Modele,
    modele_valide,
    "model"
);
chaine_validee!(
    /// Version `x.y.z[-pre]`.
    Semver,
    semver_valide,
    "semver"
);
chaine_validee!(
    /// Valeur d'indice de plan, `[a-z0-9_-]{1,40}`.
    PlanValeur,
    plan_valide,
    "plan.value"
);
chaine_validee!(
    /// Fin de fenêtre de limite de débit, UTC arrondie à la minute.
    ResetsAt,
    resets_at_valide,
    "resets_at"
);

#[derive(Deserialize)]
struct Noms {
    families: Vec<String>,
    words: Vec<String>,
}

fn version_modele(part: &str) -> bool {
    if let Some(size) = part.strip_prefix('a').and_then(|p| p.strip_suffix('b')) {
        return chiffres(size, 1, 4);
    }
    let part = part.strip_prefix(['v', 'k', 'r']).unwrap_or(part);
    let mut nums = part.strip_suffix(['b', 'm']).unwrap_or(part).split('.');
    chiffres(nums.next().unwrap_or_default(), 1, 8) && nums.all(|n| chiffres(n, 1, 4))
}

fn public(s: &str) -> bool {
    static NOMS: std::sync::LazyLock<Noms> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../../contracts/public-models.json"))
            .expect("Contrat des modèles")
    });
    let lower = s.to_ascii_lowercase();
    let mut core = lower.strip_suffix("[1m]").unwrap_or(&lower);
    for prefix in [
        "anthropic.",
        "us.anthropic.",
        "eu.anthropic.",
        "apac.anthropic.",
        "global.anthropic.",
    ] {
        if let Some(rest) = core
            .strip_prefix(prefix)
            .filter(|r| r.starts_with("claude-"))
        {
            core = rest;
            break;
        }
    }
    if let Some((base, rev)) = core.rsplit_once("-v")
        && let Some((a, b)) = rev.split_once(':')
        && chiffres(a, 1, 64)
        && chiffres(b, 1, 64)
    {
        core = base;
    }
    let mut parts = core.split('-').peekable();
    let family = parts.next().unwrap_or_default();
    let standalone = family
        .strip_prefix('o')
        .is_some_and(|v| chiffres(v, 1, 2) && !v.starts_with('0'))
        || ["qwen", "llama"].iter().any(|f| {
            family.strip_prefix(f).is_some_and(|v| {
                let (major, minor) = v.split_once('.').unwrap_or((v, "0"));
                chiffres(major, 1, 2) && chiffres(minor, 1, 2)
            })
        });
    (standalone || (parts.peek().is_some() && NOMS.families.iter().any(|f| f == family)))
        && parts.all(|p| version_modele(p) || NOMS.words.iter().any(|w| w == p))
}

impl Modele {
    pub fn public(self) -> Self {
        if public(&self.0) {
            self
        } else {
            Self("other".to_owned())
        }
    }
}

impl Semver {
    /// Clé de tri numérique ; une version finale vient après ses pré-versions.
    pub fn cle_tri(&self) -> (u32, u32, u32, bool, String) {
        let (noyau, pre) = self.0.split_once('-').unwrap_or((&self.0, ""));
        let mut it = noyau.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        (
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            pre.is_empty(),
            pre.to_owned(),
        )
    }
}

fn hex(octets: &[u8]) -> String {
    const CHIFFRES: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(octets.len() * 2);
    for o in octets {
        s.push(CHIFFRES[(o >> 4) as usize] as char);
        s.push(CHIFFRES[(o & 0x0f) as usize] as char);
    }
    s
}

fn dehex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let b = s.as_bytes();
    if b.len() != N * 2 {
        return None;
    }
    let val = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = (val(b[2 * i])? << 4) | val(b[2 * i + 1])?;
    }
    Some(out)
}

macro_rules! octets_hex {
    ($(#[$doc:meta])* $nom:ident, $n:literal, $libelle:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $nom(pub [u8; $n]);

        impl TryFrom<String> for $nom {
            type Error = Invalide;
            fn try_from(s: String) -> Result<Self, Invalide> {
                dehex::<$n>(&s).map(Self).ok_or(Invalide($libelle))
            }
        }

        impl From<$nom> for String {
            fn from(v: $nom) -> String {
                hex(&v.0)
            }
        }

        impl fmt::Display for $nom {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&hex(&self.0))
            }
        }
    };
}

octets_hex!(
    /// Empreinte de message : 128 premiers bits d'un SHA-256, hex minuscule (AD-17).
    Empreinte128,
    16,
    "fingerprint"
);
octets_hex!(
    /// SHA-256 complet, hex minuscule.
    Sha256Hex,
    32,
    "sha256"
);

// ---------------------------------------------------------------------------
// Énumérations
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outil {
    ClaudeCode,
    Codex,
    Antigravity,
    Cursor,
    Hermes,
}

impl Outil {
    pub fn nom(self) -> &'static str {
        match self {
            Outil::ClaudeCode => "claude_code",
            Outil::Codex => "codex",
            Outil::Antigravity => "antigravity",
            Outil::Cursor => "cursor",
            Outil::Hermes => "hermes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Windows,
    Macos,
    Linux,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Arch {
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "aarch64")]
    Aarch64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanSource {
    ClaudeOauth,
    CodexRateLimits,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlgoEmpreinte {
    #[default]
    #[serde(rename = "sha256-128")]
    Sha256_128,
}

/// `schema_version`, toujours 1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct SchemaV1;

impl TryFrom<u8> for SchemaV1 {
    type Error = Invalide;
    fn try_from(v: u8) -> Result<Self, Invalide> {
        if v == 1 {
            Ok(SchemaV1)
        } else {
            Err(Invalide("schema_version"))
        }
    }
}

impl From<SchemaV1> for u8 {
    fn from(_: SchemaV1) -> u8 {
        1
    }
}

// ---------------------------------------------------------------------------
// Envoi et relevé
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envoi {
    pub schema_version: SchemaV1,
    pub seq: u64,
    pub prev_hash: Option<Sha256Hex>,
    pub client: Client,
    pub releves: Vec<Releve>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    pub cli_version: Semver,
    pub os: Os,
    pub arch: Arch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Releve {
    pub day: Jour,
    pub tool: Outil,
    pub tool_versions: Vec<Semver>,
    pub parser: Parser,
    #[serde(deserialize_with = "modeles_lus")]
    pub models: Vec<UsageModele>,
    pub human_messages: u32,
    pub assistant_messages: u32,
    pub subagent_messages: u32,
    pub hours: [Heure; 24],
    pub human_gaps: EcartsHumains,
    /// Absent de `state.json` (`last_sent` garde les relevés sans empreintes).
    #[serde(default)]
    pub fingerprints: Empreintes,
    pub plan: Option<Plan>,
    pub rate_limits: Option<RateLimits>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parser {
    pub version: u32,
    pub files_read: u32,
    pub lines_parsed: u32,
    pub lines_skipped: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageModele {
    pub model: Modele,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub assistant_messages: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Heure {
    pub human_messages: u32,
    pub assistant_messages: u32,
    /// 0 à 60.
    pub active_minutes: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EcartsHumains {
    pub lt_10s: u32,
    pub s10_to_60s: u32,
    pub m1_to_5m: u32,
    pub m5_to_30m: u32,
    pub gt_30m: u32,
}

impl EcartsHumains {
    /// Range un écart (en secondes) dans sa tranche.
    pub fn ajouter(&mut self, secondes: i64) {
        let case = match secondes {
            s if s < 10 => &mut self.lt_10s,
            s if s < 60 => &mut self.s10_to_60s,
            s if s < 300 => &mut self.m1_to_5m,
            s if s < 1800 => &mut self.m5_to_30m,
            _ => &mut self.gt_30m,
        };
        *case = case.saturating_add(1);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empreintes {
    pub algo: AlgoEmpreinte,
    /// Triées, sans doublon.
    pub new: Vec<Empreinte128>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub source: PlanSource,
    pub value: PlanValeur,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimits {
    pub primary: Option<FenetreDebit>,
    pub secondary: Option<FenetreDebit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FenetreDebit {
    pub used_percent: f64,
    pub window_minutes: u32,
    pub resets_at: ResetsAt,
}

impl Releve {
    /// Relevé vide d'un jour et d'un outil.
    pub fn vide(day: Jour, tool: Outil, parser_version: u32) -> Self {
        Releve {
            day,
            tool,
            tool_versions: Vec::new(),
            parser: Parser {
                version: parser_version,
                ..Parser::default()
            },
            models: Vec::new(),
            human_messages: 0,
            assistant_messages: 0,
            subagent_messages: 0,
            hours: [Heure::default(); 24],
            human_gaps: EcartsHumains::default(),
            fingerprints: Empreintes::default(),
            plan: None,
            rate_limits: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Jamais en baisse (AD-16)
// ---------------------------------------------------------------------------

/// Chaque compteur vaut le maximum des deux relevés ; versions, plan et limites
/// viennent de `actuel`, à défaut de `ancien`. Les empreintes sont celles d'`actuel`.
pub fn fusionner(ancien: &Releve, actuel: &Releve) -> Releve {
    let mut f = actuel.clone();

    let mut versions: Vec<Semver> = ancien.tool_versions.clone();
    for v in &actuel.tool_versions {
        if !versions.contains(v) {
            versions.push(v.clone());
        }
    }
    f.tool_versions = trier_versions(versions);

    f.parser.files_read = ancien.parser.files_read.max(actuel.parser.files_read);
    f.parser.lines_parsed = ancien.parser.lines_parsed.max(actuel.parser.lines_parsed);
    f.parser.lines_skipped = ancien.parser.lines_skipped.max(actuel.parser.lines_skipped);

    let envoyes: BTreeSet<Modele> = ancien.models.iter().map(|m| m.model.clone()).collect();
    let mut modeles: BTreeMap<Modele, UsageModele> = BTreeMap::new();
    for m in quitter_other(ancien, actuel, &envoyes)
        .iter()
        .chain(actuel.models.iter())
    {
        modeles
            .entry(m.model.clone())
            .and_modify(|e| {
                e.input_tokens = e.input_tokens.max(m.input_tokens);
                e.output_tokens = e.output_tokens.max(m.output_tokens);
                e.cache_read_tokens = e.cache_read_tokens.max(m.cache_read_tokens);
                e.cache_write_tokens = e.cache_write_tokens.max(m.cache_write_tokens);
                e.reasoning_tokens = e.reasoning_tokens.max(m.reasoning_tokens);
                e.assistant_messages = e.assistant_messages.max(m.assistant_messages);
            })
            .or_insert_with(|| m.clone());
    }
    f.models = plafonner_modeles(modeles, &envoyes);

    f.human_messages = ancien.human_messages.max(actuel.human_messages);
    f.assistant_messages = ancien.assistant_messages.max(actuel.assistant_messages);
    f.subagent_messages = ancien.subagent_messages.max(actuel.subagent_messages);
    for (h, a) in f.hours.iter_mut().zip(ancien.hours.iter()) {
        h.human_messages = h.human_messages.max(a.human_messages);
        h.assistant_messages = h.assistant_messages.max(a.assistant_messages);
        h.active_minutes = h.active_minutes.max(a.active_minutes);
    }
    let (g, a) = (&mut f.human_gaps, &ancien.human_gaps);
    g.lt_10s = g.lt_10s.max(a.lt_10s);
    g.s10_to_60s = g.s10_to_60s.max(a.s10_to_60s);
    g.m1_to_5m = g.m1_to_5m.max(a.m1_to_5m);
    g.m5_to_30m = g.m5_to_30m.max(a.m5_to_30m);
    g.gt_30m = g.gt_30m.max(a.gt_30m);
    if f.plan.is_none() {
        f.plan = ancien.plan.clone();
    }
    if f.rate_limits.is_none() {
        f.rate_limits = ancien.rate_limits.clone();
    }
    f
}

/// Modèles d'`ancien`, sans ce que « other » comptait pour des modèles nommés
/// depuis : un nom ajouté au contrat déplace des tokens, il n'en crée pas. Si
/// « other » est toujours là dans `actuel`, le maximum le rétablit ensuite.
fn quitter_other(ancien: &Releve, actuel: &Releve, connus: &BTreeSet<Modele>) -> Vec<UsageModele> {
    let mut modeles = ancien.models.clone();
    let Some(i) = modeles.iter().position(|m| m.model.as_str() == "other") else {
        return modeles;
    };
    let other = &mut modeles[i];
    for m in actuel.models.iter().filter(|m| !connus.contains(&m.model)) {
        for (reste, pris) in [
            (&mut other.input_tokens, m.input_tokens),
            (&mut other.output_tokens, m.output_tokens),
            (&mut other.cache_read_tokens, m.cache_read_tokens),
            (&mut other.cache_write_tokens, m.cache_write_tokens),
            (&mut other.reasoning_tokens, m.reasoning_tokens),
        ] {
            *reste = reste.saturating_sub(pris);
        }
        other.assistant_messages = other
            .assistant_messages
            .saturating_sub(m.assistant_messages);
    }
    let vide = [
        other.input_tokens,
        other.output_tokens,
        other.cache_read_tokens,
        other.cache_write_tokens,
        other.reasoning_tokens,
        u64::from(other.assistant_messages),
    ]
    .iter()
    .all(|n| *n == 0);
    if vide {
        modeles.remove(i);
    }
    modeles
}

/// Fusionne le dernier relevé accepté et le relevé recalculé : chaque compteur
/// vaut le maximum des deux. Rend `None` si rien n'a monté (le relevé ne doit
/// pas partir) et si `actuel` n'a pas d'empreinte à envoyer. Les empreintes sont
/// celles de `actuel` (déjà filtrées).
pub fn fusion_max(ancien: &Releve, actuel: &Releve) -> Option<Releve> {
    let f = fusionner(ancien, actuel);
    // AD-16 : n'émettre que si un compteur a monté ou s'il reste des empreintes
    // à envoyer. Versions, version du parser, plan et limites ne comptent pas.
    let mut comparable = f.clone();
    comparable.fingerprints = ancien.fingerprints.clone();
    comparable.tool_versions = ancien.tool_versions.clone();
    comparable.parser.version = ancien.parser.version;
    comparable.plan = ancien.plan.clone();
    comparable.rate_limits = ancien.rate_limits.clone();
    if comparable == *ancien && f.fingerprints.new.is_empty() {
        None
    } else {
        Some(f)
    }
}

/// Ancien état ou file en attente : additionner les alias d'un même cumul
/// avant le maximum entre deux cumuls. Ne jamais additionner deux envois.
fn modeles_lus<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<UsageModele>, D::Error> {
    let mut usages = Vec::<UsageModele>::deserialize(input)?;
    let mut other: Option<UsageModele> = None;
    usages.retain(|m| {
        if public(m.model.as_str()) {
            return true;
        }
        if let Some(prev) = &mut other {
            let add = |a: u64, b| a.saturating_add(b).min(MAX_TOKENS);
            prev.input_tokens = add(prev.input_tokens, m.input_tokens);
            prev.output_tokens = add(prev.output_tokens, m.output_tokens);
            prev.cache_read_tokens = add(prev.cache_read_tokens, m.cache_read_tokens);
            prev.cache_write_tokens = add(prev.cache_write_tokens, m.cache_write_tokens);
            prev.reasoning_tokens = add(prev.reasoning_tokens, m.reasoning_tokens);
            prev.assistant_messages = prev.assistant_messages.saturating_add(m.assistant_messages);
        } else {
            other = Some(UsageModele {
                model: Modele("other".to_owned()),
                ..m.clone()
            });
        }
        false
    });
    if let Some(usage) = other {
        let i = usages.partition_point(|m| m.model < usage.model);
        usages.insert(i, usage);
    }
    Ok(usages)
}

/// Garde au plus [`MAX_MODELES`] modèles : d'abord `prioritaires` (déjà envoyés,
/// ils ne doivent pas disparaître), puis les plus gros. Triés par nom.
pub fn plafonner_modeles(
    modeles: BTreeMap<Modele, UsageModele>,
    prioritaires: &BTreeSet<Modele>,
) -> Vec<UsageModele> {
    let volume = |m: &UsageModele| {
        [
            m.input_tokens,
            m.output_tokens,
            m.cache_read_tokens,
            m.cache_write_tokens,
        ]
        .into_iter()
        .fold(0u64, u64::saturating_add)
    };
    let mut liste: Vec<UsageModele> = modeles.into_values().collect();
    if liste.len() > MAX_MODELES {
        liste.sort_by_key(|m| Reverse((prioritaires.contains(&m.model), volume(m))));
        liste.truncate(MAX_MODELES);
        liste.sort_by(|a, b| a.model.cmp(&b.model));
    }
    liste
}

/// Trie les versions par ordre numérique et garde les [`MAX_VERSIONS`] plus récentes.
pub fn trier_versions(mut versions: Vec<Semver>) -> Vec<Semver> {
    versions.sort_by_key(Semver::cle_tri);
    versions.dedup();
    let debut = versions.len().saturating_sub(MAX_VERSIONS);
    versions.split_off(debut)
}

// ---------------------------------------------------------------------------
// Sérialisation unique (AD-15)
// ---------------------------------------------------------------------------

/// Seule fonction qui produit les octets d'un envoi : `inspect` les affiche,
/// `sync` les écrira dans `outbox/` et les enverra tels quels.
pub fn serialiser(envoi: &Envoi) -> Vec<u8> {
    let mut octets =
        serde_json::to_vec_pretty(envoi).expect("A v1 upload can always be serialized");
    octets.push(b'\n');
    octets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modeles_publics_et_alias() {
        for name in [
            "claude-opus-4.6[1m]",
            "eu.anthropic.claude-haiku-4-5-v1:0",
            "claude-sonnet-4-5-20250929",
            "gpt-4o",
            "gpt-5.3-codex",
            "o1",
            "o3-mini",
            "o4-mini-high",
            "gemini-3.1-pro-preview-customtools",
            "composer-2-fast",
            "deepseek-r1",
            "qwen3-coder-32b",
            "kimi-k2-thinking",
            "glm-4.5",
            "llama-3.1-8b-instruct",
            "devstral-small-2505",
            "grok-4-fast",
            "gemini-4-neon",
            "gemini-helium-high",
            "gemini-helium-tiered-xhigh",
            "gpt-oss-120b",
            "grok-code-fast-1",
            "glm-4.5-air",
        ] {
            assert_eq!(Modele::try_from(name).unwrap().public().as_str(), name);
        }
        for name in [
            "claude-projet-client",
            "gpt-5-team",
            "o4-client",
            "qwen3-project",
            "private",
        ] {
            assert_eq!(Modele::try_from(name).unwrap().public().as_str(), "other");
        }
    }

    #[test]
    fn motifs() {
        assert!(Jour::try_from("2026-11-20").is_ok());
        assert!(Jour::try_from("2026-13-01").is_err());
        assert!(Jour::try_from("2026-1-01").is_err());
        assert!(Modele::try_from("claude-opus-4-5").is_ok());
        assert!(Modele::try_from("claude-opus-4-5[1m]").is_ok());
        assert!(Modele::try_from("<synthetic>").is_err());
        assert!(Modele::try_from("a b").is_err());
        assert!(Semver::try_from("2.1.335").is_ok());
        assert!(Semver::try_from("2.1.335-beta.1").is_ok());
        assert!(Semver::try_from("2.1").is_err());
        assert!(PlanValeur::try_from("default_claude_max_20x").is_ok());
        assert!(PlanValeur::try_from("Max").is_err());
        assert!(ResetsAt::try_from("2026-11-20T10:05:00Z").is_ok());
        assert!(ResetsAt::try_from("2026-11-20T10:05:01Z").is_err());
        assert!(Empreinte128::try_from("0123456789abcdef0123456789abcdef".to_owned()).is_ok());
        assert!(Empreinte128::try_from("0123456789ABCDEF0123456789abcdef".to_owned()).is_err());
    }

    #[test]
    fn versions_triees_numeriquement() {
        let v = ["2.1.10", "2.1.9", "2.1.10"]
            .iter()
            .map(|s| Semver::try_from(*s).unwrap())
            .collect();
        let t: Vec<String> = trier_versions(v).into_iter().map(String::from).collect();
        assert_eq!(t, ["2.1.9", "2.1.10"]);
    }

    fn releve(humains: u32, assistant: u32) -> Releve {
        let mut r = Releve::vide(Jour::try_from("2026-11-20").unwrap(), Outil::ClaudeCode, 1);
        r.human_messages = humains;
        r.assistant_messages = assistant;
        r
    }

    #[test]
    fn fusion_rien_n_a_monte() {
        assert_eq!(fusion_max(&releve(9, 9), &releve(5, 9)), None);
        assert_eq!(fusion_max(&releve(9, 9), &releve(9, 9)), None);
    }

    #[test]
    fn fusion_sans_hausse_de_compteur_meme_si_le_parser_change() {
        let mut actuel = releve(9, 9);
        actuel.parser.version = 2;
        assert_eq!(fusion_max(&releve(9, 9), &actuel), None);
    }

    #[test]
    fn version_finale_apres_sa_beta() {
        let v = ["2.1.0", "2.1.0-beta"]
            .map(|s| Semver::try_from(s).unwrap())
            .to_vec();
        let t: Vec<String> = trier_versions(v).into_iter().map(String::from).collect();
        assert_eq!(t, ["2.1.0-beta", "2.1.0"]);
    }

    fn usage(nom: &str, entree: u64) -> UsageModele {
        UsageModele {
            model: Modele::try_from(nom).unwrap(),
            input_tokens: entree,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            assistant_messages: 1,
        }
    }

    /// Purge partielle puis nouvelle activité : aucun modèle, aucune heure ni
    /// aucun écart ne baisse.
    #[test]
    fn fusion_modeles_heures_et_ecarts_jamais_en_baisse() {
        let (mut ancien, mut actuel) = (releve(5, 5), releve(1, 6));
        ancien.models = vec![usage("haiku", 7), usage("opus", 100)];
        actuel.models = vec![usage("opus", 40), usage("sonnet", 3)];
        ancien.hours[9].human_messages = 4;
        ancien.hours[9].active_minutes = 3;
        actuel.hours[9].human_messages = 1;
        ancien.human_gaps.m5_to_30m = 2;
        actuel.human_gaps.lt_10s = 1;
        let f = fusion_max(&ancien, &actuel).unwrap();
        assert_eq!(
            f.models,
            [usage("haiku", 7), usage("opus", 100), usage("sonnet", 3)]
        );
        assert_eq!(
            (f.hours[9].human_messages, f.hours[9].active_minutes),
            (4, 3)
        );
        assert_eq!((f.human_gaps.m5_to_30m, f.human_gaps.lt_10s), (2, 1));
    }

    #[test]
    fn au_dela_de_32_modeles_les_envoyes_restent_puis_les_plus_gros() {
        let (mut ancien, mut actuel) = (releve(1, 1), releve(1, 2));
        ancien.models = vec![usage("zz", 1)];
        actuel.models = (0..40u64)
            .map(|i| usage(&format!("m{i:02}"), i + 10))
            .collect();
        let f = fusion_max(&ancien, &actuel).unwrap();
        assert_eq!(f.models.len(), MAX_MODELES);
        assert_eq!(f.models.first().unwrap().model.as_str(), "m09");
        assert_eq!(f.models.last().unwrap().model.as_str(), "zz");
    }

    #[test]
    fn fusion_envoie_des_empreintes_nouvelles_sans_hausse() {
        let mut actuel = releve(1, 1);
        actuel.fingerprints.new = vec![Empreinte128([7; 16])];
        let f = fusion_max(&releve(9, 9), &actuel).unwrap();
        assert_eq!((f.human_messages, f.fingerprints.new.len()), (9, 1));
    }

    #[test]
    fn fusion_garde_les_limites_connues() {
        let mut ancien = releve(1, 1);
        ancien.rate_limits = Some(RateLimits {
            primary: None,
            secondary: None,
        });
        let f = fusion_max(&ancien, &releve(2, 1)).unwrap();
        assert_eq!(f.rate_limits, ancien.rate_limits);
    }

    #[test]
    fn limites_des_tranches_d_ecart() {
        let mut e = EcartsHumains::default();
        for s in [9, 10, 59, 60, 299, 300, 1799, 1800] {
            e.ajouter(s);
        }
        assert_eq!(
            (e.lt_10s, e.s10_to_60s, e.m1_to_5m, e.m5_to_30m, e.gt_30m),
            (1, 2, 2, 2, 1)
        );
    }

    #[test]
    fn fusion_garde_le_maximum() {
        let f = fusion_max(&releve(9, 1), &releve(5, 4)).unwrap();
        assert_eq!((f.human_messages, f.assistant_messages), (9, 4));
    }

    #[test]
    fn un_modele_renomme_quitte_other() {
        let avec = |modeles: &[(&str, u64)]| {
            let mut r = releve(1, 1);
            r.models = modeles.iter().map(|(n, e)| usage(n, *e)).collect();
            r
        };
        let lus = |r: &Releve| {
            r.models
                .iter()
                .map(|m| (m.model.as_str().to_owned(), m.input_tokens))
                .collect::<Vec<_>>()
        };
        let cas = |ancien: &[(&str, u64)], actuel: &[(&str, u64)], attendu: &[(&str, u64)]| {
            let attendu: Vec<_> = attendu.iter().map(|(n, e)| ((*n).to_owned(), *e)).collect();
            assert_eq!(lus(&fusionner(&avec(ancien), &avec(actuel))), attendu);
        };
        cas(&[("other", 100)], &[("gpt-5", 100)], &[("gpt-5", 100)]);
        cas(
            &[("other", 100)],
            &[("gpt-5", 40), ("other", 60)],
            &[("gpt-5", 40), ("other", 60)],
        );
        // Un vrai nouveau modèle ne prend rien à un « other » toujours présent.
        cas(
            &[("other", 100)],
            &[("gpt-5", 40), ("other", 100)],
            &[("gpt-5", 40), ("other", 100)],
        );
        cas(
            &[("gpt-5", 10), ("other", 100)],
            &[("gpt-5", 40)],
            &[("gpt-5", 40), ("other", 100)],
        );
    }
}
