//! Comparacao entre duas versoes de um deck e validacao completa de legalidade.
//!
//! Sao duas capacidades que o jogador usa o tempo todo e que o resto do nucleo
//! nao cobre:
//!
//! - [`diff`] responde "o que mudou da minha lista de ontem para a de hoje",
//!   por zona, em termos de copias ganhas e perdidas.
//! - [`validate`] responde "o que ainda esta errado nessa lista", devolvendo
//!   **todos** os problemas de uma vez.
//!
//! O contraste com [`Deck::validate_sizes`] e [`Deck::validate_copies`] e
//! proposital: aqueles devolvem `Result` e param no primeiro erro, o que serve
//! para um guard clause mas e pessimo de usar. Quem esta montando deck quer a
//! lista inteira de pendencias para corrigir numa passada so, e por isso aqui
//! nada e `Result`: um relatorio sempre existe, mesmo que vazio.
//!
//! Tudo e serializavel, e as colecoes saem em ordem estavel (passcode
//! crescente, severidade antes), para o JSON do front e a saida do CLI nao
//! mudarem de uma execucao para a outra.

use crate::card::CardId;
use crate::db::CardDb;
use crate::deck::{Deck, EXTRA_MAX, MAIN_MAX, MAIN_MIN, SIDE_MAX, Zone};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

// ---------------------------------------------------------------------------
// Diff
// ---------------------------------------------------------------------------

/// Que tipo de mudanca uma carta sofreu dentro de uma zona.
///
/// E redundante com `before`/`after`, mas explicito no JSON: o front filtra
/// por `kind` sem reimplementar a regra de qual contagem virou qual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// Nao estava na zona e passou a estar.
    Added,
    /// Estava na zona e saiu inteira.
    Removed,
    /// Continua na zona com outra quantidade.
    Changed,
}

impl ChangeKind {
    /// Simbolo de uma coluna para prefixar a linha no CLI.
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Added => "+",
            Self::Removed => "-",
            Self::Changed => "~",
        }
    }
}

/// A mudanca de uma carta dentro de uma zona.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardChange {
    pub id: CardId,
    /// Preenchido so por [`diff_with_db`]; o nucleo nao adivinha nome.
    #[serde(default)]
    pub name: Option<String>,
    pub before: usize,
    pub after: usize,
    pub kind: ChangeKind,
}

impl CardChange {
    /// Quantas copias entraram (positivo) ou sairam (negativo).
    pub fn delta(&self) -> isize {
        self.after as isize - self.before as isize
    }

    /// O nome, caindo no passcode quando a carta nao veio da base.
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => name.clone(),
            None => self.id.to_string(),
        }
    }
}

impl fmt::Display for CardChange {
    /// Uma linha pronta para o CLI: `~ Ash Blossom: 3 -> 2`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}: {} -> {}",
            self.kind.symbol(),
            self.label(),
            self.before,
            self.after
        )
    }
}

/// As mudancas de uma unica zona.
///
/// As tres listas vem separadas em vez de uma lista unica com `kind` porque o
/// CLI imprime em blocos ("entraram", "sairam", "mudaram") e o front costuma
/// renderizar em colunas; quem quiser tudo junto usa [`ZoneDiff::changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneDiff {
    pub zone: Zone,
    pub added: Vec<CardChange>,
    pub removed: Vec<CardChange>,
    pub changed: Vec<CardChange>,
    pub size_before: usize,
    pub size_after: usize,
}

impl ZoneDiff {
    fn empty(zone: Zone) -> Self {
        Self {
            zone,
            added: Vec::new(),
            removed: Vec::new(),
            changed: Vec::new(),
            size_before: 0,
            size_after: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }

    /// Todas as mudancas da zona, na ordem em que o CLI imprime.
    pub fn changes(&self) -> impl Iterator<Item = &CardChange> {
        self.added.iter().chain(&self.removed).chain(&self.changed)
    }

    /// Quantas cartas a zona ganhou (positivo) ou perdeu (negativo).
    pub fn size_delta(&self) -> isize {
        self.size_after as isize - self.size_before as isize
    }
}

/// Os numeros agregados do diff, para o cabecalho do relatorio.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSummary {
    /// Copias que entraram, somando as tres zonas.
    pub copies_added: usize,
    /// Copias que sairam, somando as tres zonas.
    pub copies_removed: usize,
    /// Quantas cartas distintas mudaram de alguma forma.
    pub cards_changed: usize,
    pub total_before: usize,
    pub total_after: usize,
}

impl DiffSummary {
    /// Se o deck mudou de tamanho. Trocar 1x1 nao muda, cortar uma carta sim.
    pub fn size_changed(&self) -> bool {
        self.total_before != self.total_after
    }

    pub fn size_delta(&self) -> isize {
        self.total_after as isize - self.total_before as isize
    }
}

/// O resultado de comparar dois decks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeckDiff {
    pub main: ZoneDiff,
    pub extra: ZoneDiff,
    pub side: ZoneDiff,
    pub summary: DiffSummary,
}

impl DeckDiff {
    pub fn zone(&self, zone: Zone) -> &ZoneDiff {
        match zone {
            Zone::Main => &self.main,
            Zone::Extra => &self.extra,
            Zone::Side => &self.side,
        }
    }

    /// As tres zonas na ordem canonica (main, extra, side).
    pub fn zones(&self) -> [&ZoneDiff; 3] {
        [&self.main, &self.extra, &self.side]
    }

    /// Verdadeiro quando as duas listas sao a mesma carta por carta.
    pub fn is_empty(&self) -> bool {
        self.zones().iter().all(|z| z.is_empty())
    }
}

/// Compara duas versoes de um deck, zona a zona.
///
/// So compara multiplicidade: a ordem das cartas dentro da zona e irrelevante
/// para a decklist, entao reordenar o `.ydk` nao conta como mudanca.
pub fn diff(antes: &Deck, depois: &Deck) -> DeckDiff {
    let main = diff_zone(Zone::Main, antes, depois);
    let extra = diff_zone(Zone::Extra, antes, depois);
    let side = diff_zone(Zone::Side, antes, depois);
    let summary = summarize(&main, &extra, &side, antes, depois);
    DeckDiff {
        main,
        extra,
        side,
        summary,
    }
}

/// Igual a [`diff`], mas preenche o nome das cartas que existem na base.
///
/// Fica separado para o nucleo continuar comparando deck sem precisar de base
/// carregada, que e o caso do teste e do diff de duas listas cruas.
pub fn diff_with_db(antes: &Deck, depois: &Deck, db: &CardDb) -> DeckDiff {
    let mut result = diff(antes, depois);
    for zone in [Zone::Main, Zone::Extra, Zone::Side] {
        let zone_diff = match zone {
            Zone::Main => &mut result.main,
            Zone::Extra => &mut result.extra,
            Zone::Side => &mut result.side,
        };
        for change in zone_diff
            .added
            .iter_mut()
            .chain(&mut zone_diff.removed)
            .chain(&mut zone_diff.changed)
        {
            change.name = db.get(change.id).map(|c| c.name.clone());
        }
    }
    result
}

fn diff_zone(zone: Zone, antes: &Deck, depois: &Deck) -> ZoneDiff {
    let before = antes.counts(zone);
    let after = depois.counts(zone);

    let mut result = ZoneDiff::empty(zone);
    result.size_before = antes.zone(zone).len();
    result.size_after = depois.zone(zone).len();

    // Os dois mapas ja vem ordenados por passcode; percorrer a uniao mantem a
    // saida estavel sem precisar ordenar depois.
    let mut ids: Vec<CardId> = before.keys().chain(after.keys()).copied().collect();
    ids.sort_unstable();
    ids.dedup();

    for id in ids {
        let b = before.get(&id).copied().unwrap_or(0);
        let a = after.get(&id).copied().unwrap_or(0);
        if a == b {
            continue;
        }
        let kind = if b == 0 {
            ChangeKind::Added
        } else if a == 0 {
            ChangeKind::Removed
        } else {
            ChangeKind::Changed
        };
        let change = CardChange {
            id,
            name: None,
            before: b,
            after: a,
            kind,
        };
        match kind {
            ChangeKind::Added => result.added.push(change),
            ChangeKind::Removed => result.removed.push(change),
            ChangeKind::Changed => result.changed.push(change),
        }
    }

    result
}

fn summarize(
    main: &ZoneDiff,
    extra: &ZoneDiff,
    side: &ZoneDiff,
    antes: &Deck,
    depois: &Deck,
) -> DiffSummary {
    let mut summary = DiffSummary {
        total_before: antes.total(),
        total_after: depois.total(),
        ..DiffSummary::default()
    };

    for change in [main, extra, side].iter().flat_map(|z| z.changes()) {
        summary.cards_changed += 1;
        let delta = change.delta();
        if delta > 0 {
            summary.copies_added += delta.unsigned_abs();
        } else {
            summary.copies_removed += delta.unsigned_abs();
        }
    }

    summary
}

// ---------------------------------------------------------------------------
// Validacao
// ---------------------------------------------------------------------------

/// Quao grave e um achado da validacao.
///
/// A ordem da derivacao importa: `Error` antes de `Warning` ordena o relatorio
/// com o que impede de jogar no topo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Torna o deck ilegal: o juiz nao aceita a lista.
    Error,
    /// Legal, mas suspeito o bastante para avisar.
    Warning,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Error => f.write_str("erro"),
            Self::Warning => f.write_str("aviso"),
        }
    }
}

/// O que exatamente foi encontrado.
///
/// E um enum etiquetado em vez de so uma mensagem para o front poder agir:
/// destacar a carta culpada na lista, oferecer "remover 1 copia", etc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Issue {
    /// Zona com quantidade de cartas fora do permitido.
    ZoneSize {
        zone: Zone,
        found: usize,
        min: usize,
        max: usize,
    },
    /// Main acima do minimo: legal, mas dilui as cartas que importam.
    MainDeckLarge { found: usize },
    /// Mais copias do que a banlist permite, somando as tres zonas.
    CopyLimit {
        card: CardId,
        name: String,
        found: usize,
        max: usize,
    },
    /// Carta proibida (limite zero) presente em qualquer zona.
    BannedCard {
        card: CardId,
        name: String,
        found: usize,
    },
    /// Monstro de extra deck colocado no main.
    ExtraCardInMain {
        card: CardId,
        name: String,
        copies: usize,
    },
    /// Carta de main deck colocada no extra.
    MainCardInExtra {
        card: CardId,
        name: String,
        copies: usize,
    },
    /// Passcode que nao existe na base carregada.
    UnknownCard { card: CardId },
    /// Nenhuma carta em nenhuma zona.
    EmptyDeck,
}

impl Issue {
    pub const fn severity(&self) -> Severity {
        match self {
            // Sem a carta na base nao da para afirmar que o deck e ilegal, so
            // que nao foi possivel conferir. Mesma logica para o deck vazio:
            // e rascunho, nao lista invalida.
            Self::UnknownCard { .. } | Self::EmptyDeck | Self::MainDeckLarge { .. } => {
                Severity::Warning
            }
            _ => Severity::Error,
        }
    }

    /// A zona culpada, quando o problema mora em uma so.
    pub const fn zone(&self) -> Option<Zone> {
        match self {
            Self::ZoneSize { zone, .. } => Some(*zone),
            Self::MainDeckLarge { .. } | Self::ExtraCardInMain { .. } => Some(Zone::Main),
            Self::MainCardInExtra { .. } => Some(Zone::Extra),
            // Limite de copias e banlist valem para a soma das zonas.
            _ => None,
        }
    }

    pub const fn card(&self) -> Option<CardId> {
        match self {
            Self::CopyLimit { card, .. }
            | Self::BannedCard { card, .. }
            | Self::ExtraCardInMain { card, .. }
            | Self::MainCardInExtra { card, .. }
            | Self::UnknownCard { card } => Some(*card),
            _ => None,
        }
    }

    /// Mensagem pronta em portugues, no mesmo tom das variantes de `CoreError`.
    pub fn message(&self) -> String {
        match self {
            Self::ZoneSize {
                zone,
                found,
                min,
                max,
            } => {
                if *min == 0 {
                    format!("o {} tem {found} cartas; o maximo e {max}", zone.label())
                } else {
                    format!(
                        "o {} tem {found} cartas; o permitido e de {min} a {max}",
                        zone.label()
                    )
                }
            }
            Self::MainDeckLarge { found } => format!(
                "o main deck tem {found} cartas; passar de {MAIN_MIN} reduz a chance de comprar as cartas chave"
            ),
            Self::CopyLimit {
                name, found, max, ..
            } => format!("{name} aparece {found}x somando as tres zonas; o limite e {max}x"),
            Self::BannedCard { name, found, .. } => {
                format!("{name} esta banida e aparece {found}x")
            }
            Self::ExtraCardInMain { name, copies, .. } => {
                format!("{name} e carta de extra deck mas esta {copies}x no main deck")
            }
            Self::MainCardInExtra { name, copies, .. } => {
                format!("{name} nao e carta de extra deck mas esta {copies}x no extra deck")
            }
            Self::UnknownCard { card } => {
                format!("o passcode {card} nao existe na base; nao deu para conferir a legalidade")
            }
            Self::EmptyDeck => "o deck esta vazio".to_string(),
        }
    }
}

/// Um achado da validacao: o problema mais a severidade e a mensagem prontas.
///
/// A mensagem vem materializada no struct, e nao so como metodo, para o JSON
/// do front ja chegar exibivel sem duplicar os textos em outra linguagem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    pub issue: Issue,
    pub message: String,
}

impl Finding {
    fn new(issue: Issue) -> Self {
        Self {
            severity: issue.severity(),
            message: issue.message(),
            issue,
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.severity, self.message)
    }
}

/// O relatorio completo de legalidade de um deck.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationReport {
    /// Erros primeiro, depois avisos; dentro de cada grupo, ordem estavel.
    pub findings: Vec<Finding>,
    /// Sem nenhum erro. Avisos nao tornam o deck ilegal.
    pub legal: bool,
    pub error_count: usize,
    pub warning_count: usize,
}

impl ValidationReport {
    fn new(mut issues: Vec<Issue>) -> Self {
        // Ordem estavel: severidade, zona, passcode. `sort_by_key` preserva a
        // ordem de insercao no empate, que ja e a ordem logica da checagem.
        issues.sort_by_key(|i| (i.severity(), zone_rank(i.zone()), i.card().unwrap_or(0)));

        let findings: Vec<Finding> = issues.into_iter().map(Finding::new).collect();
        let error_count = findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count();
        Self {
            legal: error_count == 0,
            error_count,
            warning_count: findings.len() - error_count,
            findings,
        }
    }

    pub fn errors(&self) -> impl Iterator<Item = &Finding> {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &Finding> {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Warning)
    }

    /// Nenhum problema de nenhuma severidade.
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }
}

/// Ordem canonica das zonas na saida (main, extra, side, depois o que nao tem zona).
const fn zone_rank(zone: Option<Zone>) -> u8 {
    match zone {
        Some(Zone::Main) => 0,
        Some(Zone::Extra) => 1,
        Some(Zone::Side) => 2,
        None => 3,
    }
}

/// Valida o deck inteiro e devolve todos os problemas de uma vez.
///
/// Reimplementa as checagens de tamanho e de copias que existem em
/// [`Deck::validate_sizes`] e [`Deck::validate_copies`] em vez de chama-las:
/// aquelas devolvem `Result` e param no primeiro erro, e aqui o ponto e
/// justamente acumular. As constantes e a regra (copias somadas nas tres
/// zonas) sao as mesmas.
pub fn validate(deck: &Deck, db: &CardDb) -> ValidationReport {
    // Um deck vazio e rascunho, nao lista ilegal: encher o relatorio de erros
    // de tamanho so atrapalharia quem acabou de abrir o editor.
    if deck.is_empty() {
        return ValidationReport::new(vec![Issue::EmptyDeck]);
    }

    let mut issues = Vec::new();

    check_sizes(deck, &mut issues);
    check_copies(deck, db, &mut issues);
    check_placement(deck, db, &mut issues);

    for card in db.missing(deck.main.iter().chain(&deck.extra).chain(&deck.side)) {
        issues.push(Issue::UnknownCard { card });
    }

    ValidationReport::new(issues)
}

fn check_sizes(deck: &Deck, issues: &mut Vec<Issue>) {
    let main = deck.main.len();
    if !(MAIN_MIN..=MAIN_MAX).contains(&main) {
        issues.push(Issue::ZoneSize {
            zone: Zone::Main,
            found: main,
            min: MAIN_MIN,
            max: MAIN_MAX,
        });
    } else if main > MAIN_MIN {
        issues.push(Issue::MainDeckLarge { found: main });
    }

    for (zone, found, max) in [
        (Zone::Extra, deck.extra.len(), EXTRA_MAX),
        (Zone::Side, deck.side.len(), SIDE_MAX),
    ] {
        if found > max {
            issues.push(Issue::ZoneSize {
                zone,
                found,
                min: 0,
                max,
            });
        }
    }
}

fn check_copies(deck: &Deck, db: &CardDb, issues: &mut Vec<Issue>) {
    // A banlist conta a soma das tres zonas: 2 no main e 2 no side de uma
    // semi-limitada ja e ilegal, mesmo que nenhuma zona passe sozinha.
    let mut totals: BTreeMap<CardId, usize> = BTreeMap::new();
    for &id in deck.main.iter().chain(&deck.extra).chain(&deck.side) {
        *totals.entry(id).or_insert(0) += 1;
    }

    for (card, found) in totals {
        // Carta fora da base vira aviso de passcode desconhecido, nao erro.
        let Some(info) = db.get(card) else {
            continue;
        };
        let max = info.max_copies();
        if max == 0 {
            // Banida merece variante propria: a correcao nao e "tire uma
            // copia", e "tire a carta".
            issues.push(Issue::BannedCard {
                card,
                name: info.name.clone(),
                found,
            });
        } else if found > max {
            issues.push(Issue::CopyLimit {
                card,
                name: info.name.clone(),
                found,
                max,
            });
        }
    }
}

fn check_placement(deck: &Deck, db: &CardDb, issues: &mut Vec<Issue>) {
    for (card, copies) in deck.counts(Zone::Main) {
        if let Some(info) = db.get(card)
            && info.belongs_to_extra_deck()
        {
            issues.push(Issue::ExtraCardInMain {
                card,
                name: info.name.clone(),
                copies,
            });
        }
    }

    for (card, copies) in deck.counts(Zone::Extra) {
        if let Some(info) = db.get(card)
            && !info.belongs_to_extra_deck()
        {
            issues.push(Issue::MainCardInExtra {
                card,
                name: info.name.clone(),
                copies,
            });
        }
    }

    // O side deck nao entra: ele pode legalmente guardar cartas de extra deck
    // para troca entre os duelos.
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Card, Frame, Supertype};

    fn carta(id: CardId, frame: Frame, limit: Option<u8>) -> Card {
        Card {
            id,
            name: format!("Carta {id}"),
            supertype: match frame {
                Frame::Spell => Supertype::Spell,
                Frame::Trap => Supertype::Trap,
                _ => Supertype::Monster,
            },
            frame,
            desc: String::new(),
            archetype: None,
            attribute: None,
            race: None,
            level: Some(4),
            atk: Some(1000),
            def: Some(1000),
            limit,
        }
    }

    /// Base com os passcodes 1..=20 como monstros normais sem restricao, mais
    /// 101..=105 como monstros de extra deck.
    fn base() -> CardDb {
        let mut db = CardDb::new();
        for id in 1..=20 {
            db.insert(carta(id, Frame::Effect, None));
        }
        for id in 101..=105 {
            db.insert(carta(id, Frame::Link, None));
        }
        db
    }

    /// Main deck legal de 40 cartas: 13 cartas 3x mais uma avulsa.
    fn main_legal() -> Vec<CardId> {
        let mut main: Vec<CardId> = (1..=13).flat_map(|id| [id, id, id]).collect();
        main.push(14);
        main
    }

    fn deck_legal() -> Deck {
        Deck {
            main: main_legal(),
            extra: vec![101, 101, 102],
            side: vec![15, 15],
        }
    }

    // -- diff ---------------------------------------------------------------

    #[test]
    fn diff_de_decks_identicos_vem_vazio() {
        let deck = deck_legal();
        let d = diff(&deck, &deck);
        assert!(d.is_empty());
        assert_eq!(d.summary.cards_changed, 0);
        assert_eq!(d.summary.copies_added, 0);
        assert_eq!(d.summary.copies_removed, 0);
        assert!(!d.summary.size_changed());
    }

    #[test]
    fn diff_de_dois_decks_vazios_vem_vazio() {
        let d = diff(&Deck::default(), &Deck::default());
        assert!(d.is_empty());
        assert_eq!(d.summary.total_before, 0);
        assert_eq!(d.summary.total_after, 0);
    }

    #[test]
    fn diff_de_deck_vazio_para_deck_cheio_e_so_entrada() {
        let depois = deck_legal();
        let d = diff(&Deck::default(), &depois);
        assert!(d.main.removed.is_empty());
        assert!(d.main.changed.is_empty());
        assert_eq!(d.main.added.len(), 14);
        assert_eq!(d.summary.copies_added, depois.total());
        assert_eq!(d.summary.copies_removed, 0);
        assert!(d.summary.size_changed());
        assert_eq!(d.summary.size_delta(), depois.total() as isize);
    }

    #[test]
    fn diff_separa_entrada_saida_e_mudanca_de_quantidade() {
        let antes = Deck {
            main: vec![1, 1, 1, 2, 3],
            ..Deck::default()
        };
        let depois = Deck {
            main: vec![1, 1, 3, 4],
            ..Deck::default()
        };
        let d = diff(&antes, &depois);

        assert_eq!(d.main.added.len(), 1);
        assert_eq!(d.main.added[0].id, 4);
        assert_eq!(d.main.added[0].kind, ChangeKind::Added);

        assert_eq!(d.main.removed.len(), 1);
        assert_eq!(d.main.removed[0].id, 2);
        assert_eq!(d.main.removed[0].delta(), -1);

        assert_eq!(d.main.changed.len(), 1);
        assert_eq!(d.main.changed[0].id, 1);
        assert_eq!(d.main.changed[0].before, 3);
        assert_eq!(d.main.changed[0].after, 2);

        assert_eq!(d.summary.cards_changed, 3);
        assert_eq!(d.summary.copies_added, 1);
        assert_eq!(d.summary.copies_removed, 2);
    }

    #[test]
    fn diff_ignora_a_ordem_das_cartas_na_zona() {
        let antes = Deck {
            main: vec![3, 1, 2, 1],
            ..Deck::default()
        };
        let depois = Deck {
            main: vec![1, 1, 2, 3],
            ..Deck::default()
        };
        assert!(diff(&antes, &depois).is_empty());
    }

    #[test]
    fn diff_nao_confunde_zonas_diferentes() {
        // Mover a carta do main para o side e saida de uma zona e entrada na
        // outra, nao "nenhuma mudanca".
        let antes = Deck {
            main: vec![7],
            ..Deck::default()
        };
        let depois = Deck {
            side: vec![7],
            ..Deck::default()
        };
        let d = diff(&antes, &depois);
        assert_eq!(d.main.removed.len(), 1);
        assert_eq!(d.side.added.len(), 1);
        assert!(d.extra.is_empty());
        assert!(!d.summary.size_changed());
        assert_eq!(d.summary.copies_added, 1);
        assert_eq!(d.summary.copies_removed, 1);
    }

    #[test]
    fn diff_pega_carta_que_so_existe_no_side() {
        let antes = Deck::default();
        let depois = Deck {
            side: vec![9, 9, 9],
            ..Deck::default()
        };
        let d = diff(&antes, &depois);
        assert!(d.main.is_empty());
        assert_eq!(d.side.added.len(), 1);
        assert_eq!(d.side.added[0].after, 3);
        assert_eq!(d.side.size_delta(), 3);
    }

    #[test]
    fn diff_registra_tamanho_de_cada_zona() {
        let antes = deck_legal();
        let mut depois = antes.clone();
        depois.main.pop();
        let d = diff(&antes, &depois);
        assert_eq!(d.main.size_before, 40);
        assert_eq!(d.main.size_after, 39);
        assert_eq!(d.main.size_delta(), -1);
        assert_eq!(d.extra.size_delta(), 0);
    }

    #[test]
    fn diff_com_base_preenche_o_nome() {
        let antes = Deck::default();
        let depois = Deck {
            main: vec![1, 999],
            ..Deck::default()
        };
        let d = diff_with_db(&antes, &depois, &base());
        let nomes: Vec<String> = d.main.added.iter().map(|c| c.label()).collect();
        assert_eq!(nomes, vec!["Carta 1".to_string(), "999".to_string()]);
    }

    #[test]
    fn linha_de_mudanca_imprime_legivel() {
        let antes = Deck {
            main: vec![1, 1, 1],
            ..Deck::default()
        };
        let depois = Deck {
            main: vec![1, 1],
            ..Deck::default()
        };
        let d = diff_with_db(&antes, &depois, &base());
        assert_eq!(d.main.changed[0].to_string(), "~ Carta 1: 3 -> 2");
    }

    #[test]
    fn changes_percorre_as_tres_listas() {
        let antes = Deck {
            main: vec![1, 1, 1, 2],
            ..Deck::default()
        };
        let depois = Deck {
            main: vec![1, 3],
            ..Deck::default()
        };
        let d = diff(&antes, &depois);
        assert_eq!(d.main.changes().count(), 3);
    }

    #[test]
    fn diff_serializa_para_json() {
        let d = diff(
            &Deck::default(),
            &Deck {
                main: vec![1, 1],
                ..Deck::default()
            },
        );
        let json = serde_json::to_string(&d).expect("diff serializa");
        assert!(json.contains("\"kind\":\"added\""));
        assert!(json.contains("\"main\""));
    }

    // -- validacao ----------------------------------------------------------

    #[test]
    fn deck_legal_nao_gera_nenhum_achado() {
        let report = validate(&deck_legal(), &base());
        assert!(report.is_clean(), "achados: {:?}", report.findings);
        assert!(report.legal);
    }

    #[test]
    fn deck_vazio_so_avisa() {
        let report = validate(&Deck::default(), &base());
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].issue, Issue::EmptyDeck);
        assert_eq!(report.findings[0].severity, Severity::Warning);
        assert!(report.legal);
    }

    #[test]
    fn main_curto_e_erro_de_tamanho() {
        let deck = Deck {
            main: vec![1; 39],
            ..Deck::default()
        };
        let report = validate(&deck, &base());
        assert!(!report.legal);
        assert!(report.findings.iter().any(|f| matches!(
            f.issue,
            Issue::ZoneSize {
                zone: Zone::Main,
                found: 39,
                ..
            }
        )));
    }

    #[test]
    fn main_acima_do_minimo_e_so_aviso() {
        let mut deck = deck_legal();
        deck.main.push(14);
        deck.main.push(15);
        let report = validate(&deck, &base());
        assert!(report.legal);
        assert_eq!(report.warning_count, 1);
        assert_eq!(report.findings[0].issue, Issue::MainDeckLarge { found: 42 });
    }

    #[test]
    fn extra_estourado_e_erro() {
        let mut deck = deck_legal();
        deck.extra = vec![101; 16];
        let report = validate(&deck, &base());
        assert!(report.errors().any(|f| matches!(
            f.issue,
            Issue::ZoneSize {
                zone: Zone::Extra,
                found: 16,
                max: EXTRA_MAX,
                ..
            }
        )));
    }

    #[test]
    fn side_estourado_e_erro() {
        let mut deck = deck_legal();
        deck.side = vec![15; 16];
        let report = validate(&deck, &base());
        assert!(report.errors().any(|f| matches!(
            f.issue,
            Issue::ZoneSize {
                zone: Zone::Side,
                found: 16,
                max: SIDE_MAX,
                ..
            }
        )));
    }

    #[test]
    fn limite_de_copias_soma_as_tres_zonas() {
        let mut db = base();
        db.insert(carta(2, Frame::Effect, Some(1)));
        // 1 copia no main e 1 no side: nenhuma zona passa sozinha, o total sim.
        let mut deck = deck_legal();
        deck.main.retain(|&id| id != 2);
        deck.main.extend([2, 15, 16]);
        deck.side.push(2);

        let report = validate(&deck, &db);
        let achado = report
            .findings
            .iter()
            .find(|f| matches!(f.issue, Issue::CopyLimit { card: 2, .. }))
            .expect("achado de limite de copias");
        assert_eq!(achado.severity, Severity::Error);
        assert!(achado.message.contains("2x"));
        assert!(achado.message.contains("limite e 1x"));
    }

    #[test]
    fn carta_banida_vira_achado_proprio_e_nao_de_limite() {
        let mut db = base();
        db.insert(carta(3, Frame::Effect, Some(0)));
        let report = validate(&deck_legal(), &db);
        assert!(report.findings.iter().any(|f| matches!(
            f.issue,
            Issue::BannedCard {
                card: 3,
                found: 3,
                ..
            }
        )));
        assert!(
            !report
                .findings
                .iter()
                .any(|f| matches!(f.issue, Issue::CopyLimit { card: 3, .. }))
        );
        assert!(!report.legal);
    }

    #[test]
    fn carta_de_extra_no_main_e_erro() {
        let mut deck = deck_legal();
        deck.main.truncate(38);
        deck.main.push(101);
        deck.main.push(101);
        let report = validate(&deck, &base());
        assert!(report.findings.iter().any(|f| matches!(
            f.issue,
            Issue::ExtraCardInMain {
                card: 101,
                copies: 2,
                ..
            }
        )));
    }

    #[test]
    fn carta_de_main_no_extra_e_erro() {
        let mut deck = deck_legal();
        deck.extra = vec![101, 5];
        let report = validate(&deck, &base());
        assert!(
            report
                .findings
                .iter()
                .any(|f| matches!(f.issue, Issue::MainCardInExtra { card: 5, .. }))
        );
    }

    #[test]
    fn carta_de_extra_no_side_e_permitida() {
        let mut deck = deck_legal();
        deck.side = vec![101, 102];
        let report = validate(&deck, &base());
        assert!(report.is_clean(), "achados: {:?}", report.findings);
    }

    #[test]
    fn passcode_fora_da_base_vira_aviso() {
        let mut deck = deck_legal();
        deck.side.push(777);
        let report = validate(&deck, &base());
        assert!(report.legal);
        assert_eq!(report.warning_count, 1);
        assert_eq!(report.findings[0].issue, Issue::UnknownCard { card: 777 });
    }

    #[test]
    fn relatorio_acumula_varios_problemas_de_uma_vez() {
        let mut db = base();
        db.insert(carta(4, Frame::Effect, Some(1)));
        let deck = Deck {
            // Main curto, com carta de extra dentro, copias demais e passcode
            // desconhecido: tudo deve sair numa passada so.
            main: vec![4, 4, 101, 999, 1],
            extra: vec![5; 16],
            side: vec![],
        };
        let report = validate(&deck, &db);

        assert!(!report.legal);
        assert!(report.error_count >= 4);
        assert_eq!(report.warning_count, 1);
        let kinds: Vec<&Issue> = report.findings.iter().map(|f| &f.issue).collect();
        assert!(kinds.iter().any(|i| matches!(i, Issue::ZoneSize { .. })));
        assert!(kinds.iter().any(|i| matches!(i, Issue::CopyLimit { .. })));
        assert!(
            kinds
                .iter()
                .any(|i| matches!(i, Issue::ExtraCardInMain { .. }))
        );
        assert!(
            kinds
                .iter()
                .any(|i| matches!(i, Issue::MainCardInExtra { .. }))
        );
        assert!(kinds.iter().any(|i| matches!(i, Issue::UnknownCard { .. })));
    }

    #[test]
    fn erros_vem_antes_dos_avisos() {
        let mut deck = deck_legal();
        deck.main.truncate(30);
        deck.main.push(888);
        let report = validate(&deck, &base());
        let severidades: Vec<Severity> = report.findings.iter().map(|f| f.severity).collect();
        let mut ordenado = severidades.clone();
        ordenado.sort_unstable();
        assert_eq!(severidades, ordenado);
        assert_eq!(report.errors().count(), report.error_count);
        assert_eq!(report.warnings().count(), report.warning_count);
    }

    #[test]
    fn validacao_e_deterministica() {
        let mut db = base();
        db.insert(carta(7, Frame::Effect, Some(1)));
        let mut deck = deck_legal();
        deck.main.push(999);
        deck.main.push(998);
        assert_eq!(validate(&deck, &db), validate(&deck, &db));
    }

    #[test]
    fn relatorio_serializa_para_json() {
        let report = validate(&Deck::default(), &base());
        let json = serde_json::to_string(&report).expect("relatorio serializa");
        assert!(json.contains("\"kind\":\"empty_deck\""));
        assert!(json.contains("\"severity\":\"warning\""));
    }

    #[test]
    fn achado_imprime_com_a_severidade() {
        let report = validate(&Deck::default(), &base());
        assert_eq!(report.findings[0].to_string(), "[aviso] o deck esta vazio");
    }
}
