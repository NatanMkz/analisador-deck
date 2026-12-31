//! Grafo de dependencias do deck.
//!
//! Cada carta e um no; existe aresta dirigida de A para B quando A da acesso a
//! B (busca para a mao, invoca, manda para o cemiterio, ou usa B como material).
//! As arestas sao inferidas do texto de efeito, no mesmo espirito do
//! [`crate::classify`]: o que existe de concreto e a redacao do Konami, que e
//! notavelmente padronizada.
//!
//! ## Decisoes de modelagem
//!
//! - **Nos sao passcodes unicos, nao copias.** Tres copias de um starter sao um
//!   no so, com `copies = 3`. O grafo responde "o que alcanca o que", e isso nao
//!   muda com a multiplicidade; quem cuida de probabilidade e o `hypergeom`.
//! - **So main e extra viram nos.** O side deck e outro pool, jogado so apos o
//!   game 1; mistura-lo faria qualquer carta de side parecer um no isolado.
//! - **O alvo do efeito e resolvido contra o deck, nao contra o universo.** Em
//!   vez de tentar entender "<X>" em abstrato, o modulo monta uma
//!   [`TargetSpec`] com as restricoes que conseguiu ler do texto (arquetipo,
//!   raca, nivel, atributo, moldura, supertipo, nome exato) e testa cada carta
//!   que o deck realmente tem. Isso e o que torna o grafo uma analise *daquele*
//!   deck.
//! - **Arestas carregam confianca e justificativa.** A inferencia erra, entao
//!   ela se explica; um alvo generico ("1 monster from your Deck") produz
//!   aresta com confianca baixa em vez de nao produzir aresta nenhuma.
//! - **Sem laco proprio.** Uma carta cujo texto casa com ela mesma (comum em
//!   arquetipos) nao gera aresta A -> A: nao informa nada e poluiria o grau.
//! - **O grafo tem ciclos.** A busca B e B busca A e situacao normal, nao
//!   patologia. Toda travessia daqui usa conjunto de visitados.
//!
//! ## Limites conhecidos da inferencia
//!
//! - Alvos amplos ("1 \"Blue-Eyes\" monster from your Deck") sao lidos como
//!   aresta para cada membro do arquetipo, o que e semanticamente correto mas
//!   deixa o subgrafo do arquetipo denso: ali o grau mede tamanho de arquetipo
//!   tanto quanto importancia da carta.
//! - Exclusoes do texto (`except "Sage with Eyes of Blue"`) e custos
//!   ("by Tributing...") sao ignorados: o grafo diz o que uma carta alcanca,
//!   nao o que ela cobra para alcancar.
//! - "Tuner" e "non-Tuner" nao sao distinguidos, porque [`Card`] nao guarda
//!   essa informacao; ambos valem como monstro generico.
//! - Condicoes de ativacao ("once per turn", "if you control...") nao entram:
//!   uma aresta diz que o caminho existe, nao que ele esta sempre aberto.

use crate::card::{Attribute, Card, CardId, Frame, Supertype};
use crate::classify::{self, Role};
use crate::cooccurrence::{MeasuredLink, SynergyTable};
use crate::db::CardDb;
use crate::deck::{Deck, Zone};
use crate::overrides::Overrides;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::OnceLock;

/// Como A da acesso a B.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    /// Leva a carta para a mao.
    Search,
    /// Coloca a carta no campo.
    SpecialSummon,
    /// Manda a carta para o cemiterio (combos de GY contam como acesso).
    SendToGy,
    /// Coloca a carta no campo virada (set a partir do deck).
    Set,
    /// B e material de invocacao de A. Aresta vai do material para o monstro.
    Material,
}

impl EdgeKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Search => "busca",
            Self::SpecialSummon => "invoca",
            Self::SendToGy => "manda ao cemitério",
            Self::Set => "coloca virada em campo",
            Self::Material => "serve de material",
        }
    }
}

/// De onde o efeito tira a carta alvo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceZone {
    Deck,
    Hand,
    Graveyard,
    Extra,
    /// Material de extra deck: a carta vem do campo, da mao ou do GY conforme
    /// o tipo de invocacao, e o texto nao diz.
    Material,
}

/// Uma aresta dirigida: `from` da acesso a `to`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub from: CardId,
    pub to: CardId,
    pub kind: EdgeKind,
    pub source: SourceZone,
    /// Quao confiavel e a inferencia, de 0.0 a 1.0. Alvo generico pontua baixo.
    pub confidence: f64,
    /// Por que a aresta existe, em linguagem humana.
    pub reason: String,
}

/// Uma carta do deck como no do grafo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: CardId,
    pub name: String,
    pub zone: Zone,
    /// Quantas copias a zona tem. Nao afeta a topologia, mas o front mostra.
    pub copies: usize,
    pub frame: Frame,
    pub supertype: Supertype,
    pub archetype: Option<String>,
    pub role: Role,
    pub out_degree: usize,
    pub in_degree: usize,
}

impl Node {
    pub const fn is_extra(&self) -> bool {
        self.frame.is_extra_deck()
    }

    pub const fn degree(&self) -> usize {
        self.in_degree + self.out_degree
    }
}

/// Carta com maior grau de saida: o motor do deck.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hub {
    pub id: CardId,
    pub name: String,
    pub out_degree: usize,
}

/// Quantos saltos cada carta esta de um ponto de partida.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DepthReport {
    /// O no de partida (tipicamente um starter).
    pub from: CardId,
    pub name: String,
    /// Distancia em saltos ate cada carta alcancada. Nao inclui a partida,
    /// salvo quando um ciclo a traz de volta.
    pub depths: BTreeMap<CardId, usize>,
    /// Quantas cartas distintas o starter alcanca.
    pub reached: usize,
    /// O salto mais longo necessario.
    pub max_depth: usize,
}

/// Quais cartas do extra deck o main consegue colocar em campo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtraReach {
    pub reachable: BTreeSet<CardId>,
    /// Cartas de extra sem caminho a partir do main: suspeitas de carta morta.
    pub unreachable: BTreeSet<CardId>,
}

/// As metricas que dao valor analitico ao grafo, prontas para serializar.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GraphMetrics {
    pub node_count: usize,
    pub edge_count: usize,
    /// Nos que nao alcancam nada e nao sao alcancados por nada.
    pub isolated: Vec<CardId>,
    pub hubs: Vec<Hub>,
    /// Componentes conexos da projecao nao dirigida, do maior para o menor.
    pub components: Vec<Vec<CardId>>,
    /// Fracao do grafo que cabe no maior componente. Perto de 1.0 e deck coeso.
    pub largest_component_ratio: f64,
    pub starter_depths: Vec<DepthReport>,
    pub extra_reach: ExtraReach,
}

/// O grafo de dependencias de um deck.
///
/// Serializa como `{ nodes, edges, unknown }`, que e o formato que o front
/// consome para desenhar com Cytoscape.js. Os indices de adjacencia sao
/// reconstruidos na desserializacao, entao nao viajam no JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "GraphWire")]
pub struct DeckGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Passcodes do deck que a base nao conhece. Viram buraco no grafo, e e
    /// melhor dizer isso do que analisar um deck pela metade em silencio.
    pub unknown: Vec<CardId>,
    /// Pares medidos num corpus, quando ha tabela. Fora de `edges` de
    /// proposito, e nao por capricho de tipo.
    ///
    /// `edges` responde "da para chegar nesta carta a partir daquela", e e o
    /// que alimenta profundidade a partir dos starters, hubs e alcance do
    /// extra. Co-ocorrencia nao diz nada sobre acesso: duas cartas podem
    /// andar sempre juntas sem que uma leve a outra. Misturadas, um par
    /// medido viraria caminho inexistente e toda metrica de alcance passaria
    /// a mentir — em silencio, que e o pior jeito.
    #[serde(default)]
    pub measured: Vec<MeasuredLink>,
    #[serde(skip)]
    adjacency: BTreeMap<CardId, BTreeSet<CardId>>,
    #[serde(skip)]
    reverse: BTreeMap<CardId, BTreeSet<CardId>>,
}

/// Forma de fio do grafo: so o que viaja no JSON.
///
/// Existe porque os indices sao cache derivado; desserializar sem reconstrui-los
/// daria um grafo mudo, que responderia "nada e alcancavel" sem erro nenhum.
#[derive(Debug, Deserialize)]
struct GraphWire {
    #[serde(default)]
    nodes: Vec<Node>,
    #[serde(default)]
    edges: Vec<Edge>,
    #[serde(default)]
    unknown: Vec<CardId>,
    #[serde(default)]
    measured: Vec<MeasuredLink>,
}

impl From<GraphWire> for DeckGraph {
    fn from(wire: GraphWire) -> Self {
        let mut graph = Self {
            nodes: wire.nodes,
            edges: wire.edges,
            unknown: wire.unknown,
            measured: wire.measured,
            adjacency: BTreeMap::new(),
            reverse: BTreeMap::new(),
        };
        graph.reindex();
        graph
    }
}

// --------------------------------------------------------------------------
// Construcao
// --------------------------------------------------------------------------

/// Monta o grafo de dependencias do deck.
///
/// Cartas ausentes da base sao ignoradas como nos e listadas em
/// [`DeckGraph::unknown`].
pub fn build(deck: &Deck, db: &CardDb) -> DeckGraph {
    build_with(deck, db, &Overrides::new())
}

/// Como [`build_with`], acrescentando os pares medidos de uma tabela.
///
/// Os pares entram em `measured`, nunca em `edges`: veja a doc do campo.
pub fn build_with_synergy(
    deck: &Deck,
    db: &CardDb,
    overrides: &Overrides,
    tabela: &SynergyTable,
) -> DeckGraph {
    let mut g = build_with(deck, db, overrides);
    let presentes: BTreeSet<CardId> = deck.main.iter().chain(&deck.extra).copied().collect();
    let mut pares = tabela.restrito_a(&presentes);
    // Mais forte primeiro, e desempate estavel para a saida nao variar entre
    // execucoes com os mesmos dados.
    pares.sort_by(|x, y| {
        y.lift
            .partial_cmp(&x.lift)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(x.a.cmp(&y.a))
            .then(x.b.cmp(&y.b))
    });
    g.measured = pares;
    g
}

/// Como [`build`], com correcoes manuais de papel nos nos.
pub fn build_with(deck: &Deck, db: &CardDb, overrides: &Overrides) -> DeckGraph {
    let mut graph = DeckGraph {
        nodes: Vec::new(),
        edges: Vec::new(),
        measured: Vec::new(),
        unknown: db.missing(deck.main.iter().chain(&deck.extra)),
        adjacency: BTreeMap::new(),
        reverse: BTreeMap::new(),
    };

    // Main e extra entram; side fica de fora de proposito (ver doc do modulo).
    let mut presentes: BTreeMap<CardId, (Zone, usize)> = BTreeMap::new();
    for (zone, ids) in [(Zone::Main, &deck.main), (Zone::Extra, &deck.extra)] {
        for &id in ids {
            let entry = presentes.entry(id).or_insert((zone, 0));
            entry.1 += 1;
        }
    }

    let cartas: Vec<(&Card, Zone, usize)> = presentes
        .iter()
        .filter_map(|(id, (zone, copies))| db.get(*id).map(|c| (c, *zone, *copies)))
        .collect();

    graph.nodes = cartas
        .iter()
        .map(|(card, zone, copies)| Node {
            id: card.id,
            name: card.name.clone(),
            zone: *zone,
            copies: *copies,
            frame: card.frame,
            supertype: card.supertype,
            archetype: card.archetype.clone(),
            role: overrides
                .role_for(card)
                .unwrap_or_else(|| classify::classify(card).role),
            out_degree: 0,
            in_degree: 0,
        })
        .collect();

    // O universo de arquetipos sai do proprio deck: sem isso nao da para saber
    // que "blue-eyes" no meio de uma frase e um nome de arquetipo.
    let arquetipos: BTreeSet<String> = cartas
        .iter()
        .filter_map(|(card, _, _)| card.archetype.as_ref())
        .map(|a| a.to_lowercase())
        .collect();

    let candidatas: Vec<&Card> = cartas.iter().map(|(card, _, _)| *card).collect();

    let mut brutas: Vec<Edge> = Vec::new();
    for (card, _, _) in &cartas {
        coletar_arestas_de_efeito(card, &candidatas, &arquetipos, &mut brutas);
        coletar_arestas_de_material(card, &candidatas, &arquetipos, &mut brutas);
    }

    graph.edges = consolidar(brutas);
    graph.reindex();
    graph
}

/// Junta arestas repetidas, mantendo a de maior confianca por (origem, destino,
/// tipo). Um mesmo texto costuma casar varias vezes com o mesmo alvo.
fn consolidar(brutas: Vec<Edge>) -> Vec<Edge> {
    let mut melhor: BTreeMap<(CardId, CardId, EdgeKind), Edge> = BTreeMap::new();
    for edge in brutas {
        let chave = (edge.from, edge.to, edge.kind);
        match melhor.get(&chave) {
            Some(atual) if atual.confidence >= edge.confidence => {}
            _ => {
                melhor.insert(chave, edge);
            }
        }
    }
    melhor.into_values().collect()
}

/// Uma regra de leitura do texto: a regex, o que a aresta significa e o verbo.
struct Rule {
    regex: &'static str,
    kind: EdgeKind,
}

/// As regras, com o alvo no grupo 1 e a zona de origem no grupo 2.
///
/// O texto chega minusculo por [`Card::normalized_desc`]. O alvo e preguicoso e
/// limitado para nao atravessar a frase inteira e casar com meio deck.
const RULES: &[Rule] = &[
    Rule {
        regex: r"add (?:\d+ |up to \d+ )?(.{0,70}?) from (?:your |the )?(deck|gy|graveyard|extra deck)(?:[^.;]{0,30}?)? to (?:your|the) hand",
        kind: EdgeKind::Search,
    },
    Rule {
        regex: r"special summon (?:\d+ |up to \d+ )?(.{0,70}?) from (?:your |the )?(deck|hand|gy|graveyard|extra deck)",
        kind: EdgeKind::SpecialSummon,
    },
    Rule {
        regex: r"send (?:\d+ |up to \d+ )?(.{0,70}?) from (?:your |the )?(deck|hand)(?:[^.;]{0,30}?)? to the (?:gy|graveyard)",
        kind: EdgeKind::SendToGy,
    },
    Rule {
        regex: r"set (?:\d+ |up to \d+ )?(.{0,70}?) from (?:your |the )?(deck|gy|graveyard)",
        kind: EdgeKind::Set,
    },
];

fn rules() -> &'static [Regex] {
    static COMPILED: OnceLock<Vec<Regex>> = OnceLock::new();
    COMPILED
        .get_or_init(|| {
            // As regexes sao constantes do crate e cobertas por teste: uma
            // invalida e bug de programacao, nao erro de runtime.
            RULES
                .iter()
                .filter_map(|r| Regex::new(r.regex).ok())
                .collect()
        })
        .as_slice()
}

fn coletar_arestas_de_efeito(
    origem: &Card,
    candidatas: &[&Card],
    arquetipos: &BTreeSet<String>,
    saida: &mut Vec<Edge>,
) {
    // Extra deck tem a linha de material no topo do texto; ela e lida a parte.
    let desc = origem.normalized_desc();
    if desc.is_empty() {
        return;
    }

    for (regex, rule) in rules().iter().zip(RULES) {
        for caps in regex.captures_iter(&desc) {
            let Some(alvo) = caps.get(1).map(|m| m.as_str()) else {
                continue;
            };
            let source = match caps.get(2).map(|m| m.as_str()) {
                Some("deck") => SourceZone::Deck,
                Some("hand") => SourceZone::Hand,
                Some("gy" | "graveyard") => SourceZone::Graveyard,
                Some("extra deck") => SourceZone::Extra,
                _ => SourceZone::Deck,
            };
            let spec = TargetSpec::parse(alvo, arquetipos);
            if !spec.is_usable() {
                continue;
            }
            for destino in candidatas {
                if destino.id == origem.id || !spec.matches(destino) {
                    continue;
                }
                saida.push(Edge {
                    from: origem.id,
                    to: destino.id,
                    kind: rule.kind,
                    source,
                    confidence: spec.confidence(),
                    reason: format!("{}: {}", rule.kind.label(), spec.describe()),
                });
            }
        }
    }
}

/// Le a linha de materiais de um monstro de extra deck e liga cada material a
/// ele. A direcao e material -> monstro, que e o que permite perguntar o que do
/// extra o main alcanca.
fn coletar_arestas_de_material(
    extra: &Card,
    candidatas: &[&Card],
    arquetipos: &BTreeSet<String>,
    saida: &mut Vec<Edge>,
) {
    if !extra.belongs_to_extra_deck() {
        return;
    }
    let Some(linha) = linha_de_materiais(&extra.desc) else {
        return;
    };

    // "1 Tuner + 1 or more non-Tuner monsters", "2 Level 4 monsters",
    // "\"Blue-Eyes White Dragon\" + 1 Dragon monster": cada fragmento e um
    // requisito independente, e qualquer carta que sirva a um deles liga.
    for fragmento in linha.split(['+', ',']) {
        let spec = TargetSpec::parse(fragmento, arquetipos);
        if !spec.is_usable() {
            continue;
        }
        for material in candidatas {
            if material.id == extra.id || !spec.matches(material) {
                continue;
            }
            saida.push(Edge {
                from: material.id,
                to: extra.id,
                kind: EdgeKind::Material,
                source: SourceZone::Material,
                confidence: spec.confidence(),
                reason: format!("{}: {}", EdgeKind::Material.label(), extra.name),
            });
        }
    }
}

/// A linha de materiais e a primeira linha do texto; sem quebra de linha, a
/// primeira frase. Konami escreve sempre assim nos monstros de extra deck.
fn linha_de_materiais(desc: &str) -> Option<String> {
    let bruto = desc.lines().next().unwrap_or_default().trim();
    let bruto = if bruto.is_empty() { desc } else { bruto };
    let corte = bruto.find('.').unwrap_or(bruto.len());
    let linha = bruto[..corte].trim().to_lowercase();
    if linha.is_empty() { None } else { Some(linha) }
}

// --------------------------------------------------------------------------
// Resolucao do alvo
// --------------------------------------------------------------------------

/// Racas conhecidas, para reconhecer "Dragon monster" e afins.
const RACES: &[&str] = &[
    "aqua",
    "beast-warrior",
    "beast",
    "creator god",
    "cyberse",
    "dinosaur",
    "divine-beast",
    "dragon",
    "fairy",
    "fiend",
    "fish",
    "insect",
    "machine",
    "plant",
    "psychic",
    "pyro",
    "reptile",
    "rock",
    "sea serpent",
    "spellcaster",
    "thunder",
    "warrior",
    "winged beast",
    "wyrm",
    "zombie",
];

const ATTRIBUTES: &[(&str, Attribute)] = &[
    ("dark", Attribute::Dark),
    ("light", Attribute::Light),
    ("earth", Attribute::Earth),
    ("water", Attribute::Water),
    ("fire", Attribute::Fire),
    ("wind", Attribute::Wind),
    ("divine", Attribute::Divine),
];

const FRAMES: &[(&str, Frame)] = &[
    ("fusion monster", Frame::Fusion),
    ("synchro monster", Frame::Synchro),
    ("xyz monster", Frame::Xyz),
    ("link monster", Frame::Link),
    ("ritual monster", Frame::Ritual),
    ("pendulum monster", Frame::Pendulum),
    ("normal monster", Frame::Normal),
    ("effect monster", Frame::Effect),
];

/// Como comparar o nivel. "Level 8 or higher Dragon monster" nao e nivel 8.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LevelOp {
    #[default]
    Exact,
    AtLeast,
    AtMost,
}

impl LevelOp {
    const fn allows(self, card: u8, alvo: u8) -> bool {
        match self {
            Self::Exact => card == alvo,
            Self::AtLeast => card >= alvo,
            Self::AtMost => card <= alvo,
        }
    }
}

/// O que o texto exige do alvo. Restricoes ausentes nao restringem; as
/// presentes valem todas de uma vez (conjuncao).
#[derive(Debug, Clone, Default, PartialEq)]
struct TargetSpec {
    exact_name: Option<String>,
    archetype: Option<String>,
    race: Option<String>,
    attribute: Option<Attribute>,
    level: Option<u8>,
    level_op: LevelOp,
    frame: Option<Frame>,
    supertype: Option<Supertype>,
    raw: String,
}

fn level_regex() -> &'static Option<Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b(?:level|rank|link)[ -](\d{1,2})\b( or higher| or lower| or less| or more)?")
            .ok()
    })
}

fn quoted_regex() -> &'static Option<Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""([^"]{2,80})""#).ok())
}

impl TargetSpec {
    fn parse(fragmento: &str, arquetipos: &BTreeSet<String>) -> Self {
        let texto = fragmento.to_lowercase();
        let mut spec = Self {
            raw: texto.trim().to_string(),
            ..Self::default()
        };

        // Nome entre aspas e a forma mais forte: o texto nomeia a carta.
        // Excecao: Konami tambem escreve o arquetipo entre aspas, como em
        // `1 non-Tuner "Blue-Eyes" monster`. Ai as aspas valem arquetipo, nao
        // nome; tratar como nome exato nao casaria com carta nenhuma.
        if let Some(re) = quoted_regex().as_ref()
            && let Some(caps) = re.captures(&texto)
            && let Some(nome) = caps.get(1)
        {
            let nome = nome.as_str().trim();
            if arquetipos.contains(nome) {
                spec.archetype = Some(nome.to_string());
            } else {
                spec.exact_name = Some(nome.to_string());
            }
        }

        // Arquetipo mais longo primeiro: "blue-eyes alternative" antes de
        // "blue-eyes", senao o prefixo ganharia sempre.
        if spec.archetype.is_none() {
            let mut ordenados: Vec<&String> = arquetipos.iter().collect();
            ordenados.sort_by_key(|a| std::cmp::Reverse(a.len()));
            for arq in ordenados {
                if texto.contains(arq.as_str()) {
                    spec.archetype = Some(arq.clone());
                    break;
                }
            }
        }

        for race in RACES {
            if texto.contains(race) {
                spec.race = Some((*race).to_string());
                break;
            }
        }

        for (palavra, attr) in ATTRIBUTES {
            // "divine-beast" e raca, nao atributo; ja capturada acima.
            if texto.contains(palavra) && spec.race.as_deref() != Some("divine-beast") {
                spec.attribute = Some(*attr);
                break;
            }
        }

        if let Some(re) = level_regex().as_ref()
            && let Some(caps) = re.captures(&texto)
            && let Some(n) = caps.get(1)
            && let Ok(v) = n.as_str().parse::<u8>()
        {
            spec.level = Some(v);
            spec.level_op = match caps.get(2).map(|m| m.as_str().trim()) {
                Some("or higher" | "or more") => LevelOp::AtLeast,
                Some("or lower" | "or less") => LevelOp::AtMost,
                _ => LevelOp::Exact,
            };
        }

        for (palavra, frame) in FRAMES {
            if texto.contains(palavra) {
                spec.frame = Some(*frame);
                break;
            }
        }

        spec.supertype = if texto.contains("monster") || spec.race.is_some() || spec.level.is_some()
        {
            Some(Supertype::Monster)
        } else if texto.contains("spell") || texto.contains("magic") {
            Some(Supertype::Spell)
        } else if texto.contains("trap") {
            Some(Supertype::Trap)
        } else {
            None
        };

        spec
    }

    /// Quanto o alvo restringe. Serve tanto de filtro quanto de confianca.
    fn specificity(&self) -> u32 {
        if self.exact_name.is_some() {
            return 10;
        }
        let mut s = 0;
        s += u32::from(self.archetype.is_some()) * 4;
        s += u32::from(self.race.is_some()) * 3;
        s += u32::from(self.level.is_some()) * 3;
        s += u32::from(self.attribute.is_some()) * 2;
        s += u32::from(self.frame.is_some()) * 2;
        s += u32::from(self.supertype.is_some());
        s
    }

    /// Um alvo que nao restringe nada ("add 1 card from your Deck") ligaria o
    /// deck inteiro e nao diria nada; descartar e mais honesto.
    fn is_usable(&self) -> bool {
        self.specificity() >= 1
    }

    fn confidence(&self) -> f64 {
        match self.specificity() {
            10.. => 0.95,
            5..=9 => 0.8,
            3..=4 => 0.65,
            _ => 0.4,
        }
    }

    fn describe(&self) -> String {
        if let Some(nome) = &self.exact_name {
            return nome.clone();
        }
        if self.raw.is_empty() {
            "alvo generico".to_string()
        } else {
            self.raw.clone()
        }
    }

    fn matches(&self, card: &Card) -> bool {
        if let Some(nome) = &self.exact_name {
            // Nome exato dispensa o resto: o texto ja apontou a carta.
            return card.name.to_lowercase() == *nome;
        }
        if let Some(st) = self.supertype
            && card.supertype != st
        {
            return false;
        }
        if let Some(arq) = &self.archetype
            && card.archetype.as_ref().map(|a| a.to_lowercase()).as_deref() != Some(arq.as_str())
        {
            return false;
        }
        if let Some(race) = &self.race
            && card.race.as_ref().map(|r| r.to_lowercase()).as_deref() != Some(race.as_str())
        {
            return false;
        }
        if let Some(attr) = self.attribute
            && card.attribute != Some(attr)
        {
            return false;
        }
        if let Some(level) = self.level
            && !card.level.is_some_and(|l| self.level_op.allows(l, level))
        {
            return false;
        }
        if let Some(frame) = self.frame
            && card.frame != frame
        {
            return false;
        }
        true
    }
}

// --------------------------------------------------------------------------
// Travessias e metricas
// --------------------------------------------------------------------------

impl DeckGraph {
    /// Recalcula indices de adjacencia e graus a partir de `edges`.
    fn reindex(&mut self) {
        self.adjacency.clear();
        self.reverse.clear();
        for node in &self.nodes {
            self.adjacency.entry(node.id).or_default();
            self.reverse.entry(node.id).or_default();
        }
        for edge in &self.edges {
            self.adjacency.entry(edge.from).or_default().insert(edge.to);
            self.reverse.entry(edge.to).or_default().insert(edge.from);
        }
        // Grau conta vizinhos distintos, nao arestas: duas arestas A -> B de
        // tipos diferentes continuam sendo um caminho so.
        for node in &mut self.nodes {
            node.out_degree = self.adjacency.get(&node.id).map_or(0, BTreeSet::len);
            node.in_degree = self.reverse.get(&node.id).map_or(0, BTreeSet::len);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn node(&self, id: CardId) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    fn name_of(&self, id: CardId) -> String {
        self.node(id)
            .map_or_else(|| id.to_string(), |n| n.name.clone())
    }

    /// Vizinhos diretos de saida: o que esta carta da acesso em um salto.
    pub fn successors(&self, id: CardId) -> BTreeSet<CardId> {
        self.adjacency.get(&id).cloned().unwrap_or_default()
    }

    /// Quem da acesso a esta carta em um salto.
    pub fn predecessors(&self, id: CardId) -> BTreeSet<CardId> {
        self.reverse.get(&id).cloned().unwrap_or_default()
    }

    /// Todas as cartas alcancaveis a partir de `id`, em qualquer numero de
    /// saltos (busca em largura).
    ///
    /// O proprio `id` so aparece no resultado se algum ciclo o alcancar de
    /// volta, o que e informacao util: significa loop de busca.
    pub fn reachable_from(&self, id: CardId) -> BTreeSet<CardId> {
        self.depth_from(id).into_keys().collect()
    }

    /// Distancia em saltos de `id` ate cada carta que ele alcanca.
    pub fn depth_from(&self, id: CardId) -> BTreeMap<CardId, usize> {
        // O proprio mapa de profundidades faz as vezes de conjunto de
        // visitados. A origem nao entra nele de saida: assim, se um ciclo a
        // alcancar de volta, ela aparece com a distancia do ciclo em vez de
        // ser silenciada.
        let mut depths: BTreeMap<CardId, usize> = BTreeMap::new();
        let mut fila: VecDeque<(CardId, usize)> = VecDeque::from([(id, 0)]);

        while let Some((atual, d)) = fila.pop_front() {
            for vizinho in self.successors(atual) {
                // Sem este corte o grafo ciclico rodaria para sempre.
                if depths.contains_key(&vizinho) {
                    continue;
                }
                depths.insert(vizinho, d + 1);
                fila.push_back((vizinho, d + 1));
            }
        }
        depths
    }

    /// Cartas que nao alcancam nada e nao sao alcancadas: as suspeitas de nao
    /// deverem estar no deck.
    pub fn isolated(&self) -> Vec<CardId> {
        self.nodes
            .iter()
            .filter(|n| n.degree() == 0)
            .map(|n| n.id)
            .collect()
    }

    /// As cartas com maior grau de saida, do maior para o menor.
    pub fn hubs(&self, limit: usize) -> Vec<Hub> {
        let mut ordenados: Vec<&Node> = self.nodes.iter().filter(|n| n.out_degree > 0).collect();
        // Desempate por id para o resultado ser estavel entre execucoes.
        ordenados.sort_by(|a, b| b.out_degree.cmp(&a.out_degree).then(a.id.cmp(&b.id)));
        ordenados
            .into_iter()
            .take(limit)
            .map(|n| Hub {
                id: n.id,
                name: n.name.clone(),
                out_degree: n.out_degree,
            })
            .collect()
    }

    /// Componentes conexos da projecao nao dirigida, do maior para o menor.
    ///
    /// A direcao e ignorada de proposito: dois engines que se alimentam em um
    /// sentido so ainda sao o mesmo engine para quem monta o deck.
    pub fn components(&self) -> Vec<Vec<CardId>> {
        let mut visitados: BTreeSet<CardId> = BTreeSet::new();
        let mut componentes: Vec<Vec<CardId>> = Vec::new();

        for node in &self.nodes {
            if !visitados.insert(node.id) {
                continue;
            }
            let mut componente: Vec<CardId> = vec![node.id];
            let mut fila: VecDeque<CardId> = VecDeque::from([node.id]);
            while let Some(atual) = fila.pop_front() {
                let vizinhos = self
                    .successors(atual)
                    .into_iter()
                    .chain(self.predecessors(atual));
                for vizinho in vizinhos {
                    if visitados.insert(vizinho) {
                        componente.push(vizinho);
                        fila.push_back(vizinho);
                    }
                }
            }
            componente.sort_unstable();
            componentes.push(componente);
        }
        componentes.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
        componentes
    }

    /// Os nos classificados como starter, que sao os pontos de partida naturais.
    pub fn starters(&self) -> Vec<CardId> {
        self.nodes
            .iter()
            .filter(|n| n.role == Role::Starter && n.zone == Zone::Main)
            .map(|n| n.id)
            .collect()
    }

    /// Profundidade a partir de cada starter: quantos saltos ate o resto.
    pub fn starter_depths(&self) -> Vec<DepthReport> {
        self.starters()
            .into_iter()
            .map(|id| self.depth_report(id))
            .collect()
    }

    pub fn depth_report(&self, id: CardId) -> DepthReport {
        let depths = self.depth_from(id);
        DepthReport {
            from: id,
            name: self.name_of(id),
            reached: depths.len(),
            max_depth: depths.values().copied().max().unwrap_or(0),
            depths,
        }
    }

    /// Quais cartas do extra deck o main consegue por em campo, e quais nao.
    ///
    /// Alcancavel aqui significa "existe caminho de alguma carta do main ate
    /// ela", seja por material, seja por invocacao direta do extra.
    pub fn extra_deck_reach(&self) -> ExtraReach {
        let mut alcancadas: BTreeSet<CardId> = BTreeSet::new();
        let extras: BTreeSet<CardId> = self
            .nodes
            .iter()
            .filter(|n| n.zone == Zone::Extra || n.is_extra())
            .map(|n| n.id)
            .collect();

        for node in self.nodes.iter().filter(|n| n.zone == Zone::Main) {
            for id in self.reachable_from(node.id) {
                if extras.contains(&id) {
                    alcancadas.insert(id);
                }
            }
        }

        ExtraReach {
            unreachable: extras.difference(&alcancadas).copied().collect(),
            reachable: alcancadas,
        }
    }

    /// Todas as metricas de uma vez, no formato que o front consome.
    pub fn metrics(&self) -> GraphMetrics {
        let components = self.components();
        let maior = components.first().map_or(0, Vec::len);
        let total = self.nodes.len();
        GraphMetrics {
            node_count: total,
            edge_count: self.edges.len(),
            isolated: self.isolated(),
            hubs: self.hubs(5),
            largest_component_ratio: if total == 0 {
                0.0
            } else {
                maior as f64 / total as f64
            },
            components,
            starter_depths: self.starter_depths(),
            extra_reach: self.extra_deck_reach(),
        }
    }
}

#[cfg(test)]
mod testes_sinergia {
    use super::*;
    use crate::cooccurrence::{MeasuredLink, SynergyTable, TABLE_VERSION};

    fn tabela(pares: &[(CardId, CardId, f64)]) -> SynergyTable {
        SynergyTable {
            version: TABLE_VERSION,
            corpus_size: 120,
            corpus_label: Some("teste".into()),
            cards_considered: 50,
            pairs_tested: 1225,
            max_q: 0.05,
            min_lift: 1.5,
            pairs: pares
                .iter()
                .map(|&(a, b, lift)| MeasuredLink {
                    a: a.min(b),
                    b: a.max(b),
                    lift,
                    q_value: 0.001,
                    decks_both: 40,
                })
                .collect(),
        }
    }

    /// Carta minima: sem texto, para nenhuma aresta de acesso nascer sozinha.
    fn carta(id: CardId, nome: &str) -> Card {
        Card {
            id,
            name: nome.into(),
            supertype: Supertype::Monster,
            frame: Frame::Effect,
            desc: String::new(),
            archetype: None,
            attribute: Some(Attribute::Light),
            race: Some("Dragon".into()),
            level: Some(4),
            atk: Some(1500),
            def: Some(1000),
            limit: None,
        }
    }

    /// O ponto todo da separacao: um par medido nao pode virar caminho.
    #[test]
    fn par_medido_nao_entra_nas_arestas_nem_nas_metricas() {
        let deck = Deck {
            main: vec![89631139; 3],
            extra: vec![],
            side: vec![],
        };
        let mut db = CardDb::default();
        db.insert(carta(89631139, "Blue-Eyes White Dragon"));
        db.insert(carta(38120068, "Trade-In"));
        let mut deck = deck;
        deck.main.push(38120068);

        let sem = build_with(&deck, &db, &Overrides::new());
        let com = build_with_synergy(
            &deck,
            &db,
            &Overrides::new(),
            &tabela(&[(89631139, 38120068, 4.2)]),
        );

        assert_eq!(com.edges, sem.edges, "arestas de acesso nao podem mudar");
        assert_eq!(com.measured.len(), 1);
        let m = com.metrics();
        assert_eq!(
            m.edge_count,
            sem.metrics().edge_count,
            "metrica contaminada"
        );
    }

    #[test]
    fn par_fora_do_deck_e_descartado() {
        let deck = Deck {
            main: vec![89631139],
            extra: vec![],
            side: vec![],
        };
        let mut db = CardDb::default();
        db.insert(carta(89631139, "Blue-Eyes White Dragon"));
        // 111/222 nao estao no deck; 89631139 so tem metade do par.
        let t = tabela(&[(111, 222, 9.0), (89631139, 222, 9.0)]);
        let g = build_with_synergy(&deck, &db, &Overrides::new(), &t);
        assert!(g.measured.is_empty(), "sobrou {:?}", g.measured);
    }

    #[test]
    fn pares_saem_do_mais_forte_para_o_mais_fraco() {
        let deck = Deck {
            main: vec![1, 2, 3],
            extra: vec![],
            side: vec![],
        };
        let mut db = CardDb::default();
        for id in [1u32, 2, 3] {
            db.insert(carta(id, &format!("c{id}")));
        }
        let t = tabela(&[(1, 2, 2.0), (2, 3, 7.0), (1, 3, 4.0)]);
        let g = build_with_synergy(&deck, &db, &Overrides::new(), &t);
        let lifts: Vec<f64> = g.measured.iter().map(|m| m.lift).collect();
        assert_eq!(lifts, vec![7.0, 4.0, 2.0], "ordem errada");
    }

    /// Um grafo antigo, sem o campo, ainda tem de ser lido.
    #[test]
    fn json_sem_measured_continua_valido() {
        let j = r#"{"nodes":[],"edges":[],"unknown":[]}"#;
        let g: DeckGraph = serde_json::from_str(j).expect("devia aceitar");
        assert!(g.measured.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monstro(id: CardId, nome: &str, desc: &str) -> Card {
        Card {
            id,
            name: nome.into(),
            supertype: Supertype::Monster,
            frame: Frame::Effect,
            desc: desc.into(),
            archetype: None,
            attribute: Some(Attribute::Light),
            race: Some("Dragon".into()),
            level: Some(4),
            atk: Some(1500),
            def: Some(1000),
            limit: None,
        }
    }

    fn com_arquetipo(mut c: Card, arq: &str) -> Card {
        c.archetype = Some(arq.into());
        c
    }

    /// Deck minimo: um buscador de arquetipo, dois alvos do arquetipo, uma
    /// carta sem relacao nenhuma e um monstro de extra deck.
    fn cenario() -> (Deck, CardDb) {
        let buscador = com_arquetipo(
            monstro(
                1,
                "Serpa Sabio",
                "You can add 1 Serpa monster from your Deck to your hand.",
            ),
            "Serpa",
        );
        let alvo_a = com_arquetipo(monstro(2, "Serpa Jovem", "A young serpa."), "Serpa");
        let alvo_b = com_arquetipo(
            monstro(
                3,
                "Serpa Anciao",
                "You can Special Summon 1 Serpa monster from your GY.",
            ),
            "Serpa",
        );
        let estranha = Card {
            archetype: None,
            race: Some("Fiend".into()),
            attribute: Some(Attribute::Dark),
            ..monstro(4, "Forasteiro", "A lonely fiend with nothing to do.")
        };
        let extra = Card {
            frame: Frame::Xyz,
            level: Some(4),
            desc: "2 Level 4 monsters\nOnce per turn: draw 1 card.".into(),
            ..monstro(5, "Serpa Suprema", "")
        };

        let mut deck = Deck::default();
        deck.main.extend([1, 1, 1, 2, 3, 4]);
        deck.extra.push(5);
        let db: CardDb = [buscador, alvo_a, alvo_b, estranha, extra]
            .into_iter()
            .collect();
        (deck, db)
    }

    #[test]
    fn as_regras_de_texto_compilam() {
        // Protege contra uma regex quebrada ser silenciosamente ignorada.
        assert_eq!(rules().len(), RULES.len());
        assert!(level_regex().is_some());
        assert!(quoted_regex().is_some());
    }

    #[test]
    fn busca_por_arquetipo_gera_aresta_para_cada_membro() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        let destinos = g.successors(1);
        assert!(destinos.contains(&2), "deveria buscar Serpa Jovem");
        assert!(destinos.contains(&3), "deveria buscar Serpa Anciao");
        assert!(!destinos.contains(&4), "Forasteiro nao e do arquetipo");
    }

    #[test]
    fn nao_cria_laco_da_carta_para_ela_mesma() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        assert!(g.edges.iter().all(|e| e.from != e.to));
    }

    #[test]
    fn copias_viram_um_no_so_com_contagem() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        assert_eq!(g.nodes.len(), 5);
        let buscador = g.node(1).expect("no 1 existe");
        assert_eq!(buscador.copies, 3);
    }

    #[test]
    fn side_deck_fica_de_fora_do_grafo() {
        let (mut deck, mut db) = cenario();
        db.insert(monstro(9, "Lateral", "A side card."));
        deck.side.push(9);
        let g = build(&deck, &db);
        assert!(g.node(9).is_none());
    }

    #[test]
    fn passcode_fora_da_base_vira_desconhecido_e_nao_no() {
        let (mut deck, db) = cenario();
        deck.main.push(777);
        let g = build(&deck, &db);
        assert_eq!(g.unknown, vec![777]);
        assert!(g.node(777).is_none());
    }

    #[test]
    fn graus_refletem_as_arestas() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        let buscador = g.node(1).expect("no 1 existe");
        assert_eq!(buscador.out_degree, g.successors(1).len());
        assert!(buscador.out_degree >= 2);
        let jovem = g.node(2).expect("no 2 existe");
        assert!(jovem.in_degree >= 1);
    }

    #[test]
    fn carta_sem_relacao_aparece_como_isolada() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        // Sem o extra o Forasteiro fica sem nenhuma relacao: nao e do
        // arquetipo e, sem o Xyz, nao serve de material para nada.
        let mut sem_extra = deck.clone();
        sem_extra.extra.clear();
        let g2 = build(&sem_extra, &db);
        assert!(g2.isolated().contains(&4));
        assert!(!g.isolated().contains(&1));
    }

    #[test]
    fn material_de_extra_deck_liga_do_main_para_o_extra() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        // "2 Level 4 monsters": todo monstro de nivel 4 do main e material.
        assert!(g.successors(2).contains(&5));
        let reach = g.extra_deck_reach();
        assert!(reach.reachable.contains(&5));
        assert!(reach.unreachable.is_empty());
    }

    #[test]
    fn extra_sem_material_no_deck_e_apontado_como_morto() {
        let (mut deck, mut db) = cenario();
        let morta = Card {
            frame: Frame::Fusion,
            race: Some("Zombie".into()),
            desc: "2 Zombie monsters\nCannot be destroyed by battle.".into(),
            ..monstro(6, "Fusao Morta", "")
        };
        db.insert(morta);
        deck.extra.push(6);
        let g = build(&deck, &db);
        let reach = g.extra_deck_reach();
        assert!(reach.unreachable.contains(&6), "nenhum zombie no deck");
        assert!(reach.reachable.contains(&5));
    }

    #[test]
    fn travessia_termina_mesmo_com_ciclo() {
        // A busca B, B busca A: a BFS tem que parar.
        let a = com_arquetipo(
            monstro(
                10,
                "Eco A",
                "You can add 1 Eco monster from your Deck to your hand.",
            ),
            "Eco",
        );
        let b = com_arquetipo(
            monstro(
                11,
                "Eco B",
                "You can add 1 Eco monster from your Deck to your hand.",
            ),
            "Eco",
        );
        let mut deck = Deck::default();
        deck.main.extend([10, 11]);
        let db: CardDb = [a, b].into_iter().collect();
        let g = build(&deck, &db);

        assert!(g.successors(10).contains(&11));
        assert!(g.successors(11).contains(&10));
        // O proprio no volta a aparecer, porque o ciclo o alcanca de novo.
        let alcancadas = g.reachable_from(10);
        assert!(alcancadas.contains(&11));
        assert!(alcancadas.contains(&10), "o ciclo retorna a origem");
    }

    #[test]
    fn profundidade_cresce_com_a_corrente() {
        // A busca B, B busca C, C nao busca nada: corrente de dois saltos.
        let a = monstro(
            20,
            "Primeiro",
            "You can add 1 \"Segundo\" from your Deck to your hand.",
        );
        let b = monstro(
            21,
            "Segundo",
            "You can add 1 \"Terceiro\" from your Deck to your hand.",
        );
        let c = monstro(22, "Terceiro", "Nothing happens.");
        let mut deck = Deck::default();
        deck.main.extend([20, 21, 22]);
        let db: CardDb = [a, b, c].into_iter().collect();
        let g = build(&deck, &db);

        let d = g.depth_from(20);
        assert_eq!(d.get(&21), Some(&1));
        assert_eq!(d.get(&22), Some(&2));
        let rel = g.depth_report(20);
        assert_eq!(rel.max_depth, 2);
        assert_eq!(rel.reached, 2);
    }

    #[test]
    fn nome_exato_entre_aspas_liga_so_aquela_carta() {
        let a = monstro(
            30,
            "Chamador",
            "You can add 1 \"Chamado\" from your Deck to your hand.",
        );
        let b = monstro(31, "Chamado", "Nothing.");
        let c = monstro(32, "Outro", "Nothing.");
        let mut deck = Deck::default();
        deck.main.extend([30, 31, 32]);
        let db: CardDb = [a, b, c].into_iter().collect();
        let g = build(&deck, &db);
        assert_eq!(g.successors(30), BTreeSet::from([31]));
        let aresta = g
            .edges
            .iter()
            .find(|e| e.from == 30)
            .expect("a aresta existe");
        assert!(aresta.confidence > 0.9, "nome exato e alta confianca");
    }

    #[test]
    fn restricao_de_nivel_e_raca_valem_juntas() {
        let buscador = monstro(
            40,
            "Seletivo",
            "You can Special Summon 1 Level 4 Dragon monster from your Deck.",
        );
        let certo = monstro(41, "Dragao 4", "Nothing.");
        let nivel_errado = Card {
            level: Some(6),
            ..monstro(42, "Dragao 6", "Nothing.")
        };
        let raca_errada = Card {
            race: Some("Warrior".into()),
            ..monstro(43, "Guerreiro 4", "Nothing.")
        };
        let mut deck = Deck::default();
        deck.main.extend([40, 41, 42, 43]);
        let db: CardDb = [buscador, certo, nivel_errado, raca_errada]
            .into_iter()
            .collect();
        let g = build(&deck, &db);
        assert_eq!(g.successors(40), BTreeSet::from([41]));
    }

    #[test]
    fn magia_nao_casa_com_alvo_de_monstro() {
        let buscador = monstro(
            50,
            "Buscador",
            "You can add 1 Dragon monster from your Deck to your hand.",
        );
        let magia = Card {
            supertype: Supertype::Spell,
            frame: Frame::Spell,
            level: None,
            race: Some("Dragon".into()),
            attribute: None,
            ..monstro(51, "Magia Dragao", "Nothing.")
        };
        let mut deck = Deck::default();
        deck.main.extend([50, 51]);
        let db: CardDb = [buscador, magia].into_iter().collect();
        let g = build(&deck, &db);
        assert!(g.successors(50).is_empty());
    }

    #[test]
    fn mandar_do_deck_para_o_cemiterio_e_acesso() {
        let a = com_arquetipo(
            monstro(
                60,
                "Coveiro",
                "You can send 1 Tumba monster from your Deck to the GY.",
            ),
            "Tumba",
        );
        let b = com_arquetipo(monstro(61, "Tumba Viva", "Nothing."), "Tumba");
        let mut deck = Deck::default();
        deck.main.extend([60, 61]);
        let db: CardDb = [a, b].into_iter().collect();
        let g = build(&deck, &db);
        let aresta = g
            .edges
            .iter()
            .find(|e| e.from == 60 && e.to == 61)
            .expect("a aresta existe");
        assert_eq!(aresta.kind, EdgeKind::SendToGy);
        assert_eq!(aresta.source, SourceZone::Deck);
    }

    #[test]
    fn componentes_separam_engines_desconectados() {
        let a1 = com_arquetipo(
            monstro(
                70,
                "A um",
                "You can add 1 Alfa monster from your Deck to your hand.",
            ),
            "Alfa",
        );
        let a2 = com_arquetipo(monstro(71, "A dois", "Nothing."), "Alfa");
        let b1 = com_arquetipo(
            monstro(
                72,
                "B um",
                "You can add 1 Beta monster from your Deck to your hand.",
            ),
            "Beta",
        );
        let b2 = com_arquetipo(monstro(73, "B dois", "Nothing."), "Beta");
        let mut deck = Deck::default();
        deck.main.extend([70, 71, 72, 73]);
        let db: CardDb = [a1, a2, b1, b2].into_iter().collect();
        let g = build(&deck, &db);

        let comps = g.components();
        assert_eq!(comps.len(), 2, "dois engines separados: {comps:?}");
        assert!(comps.iter().all(|c| c.len() == 2));
        assert!((g.metrics().largest_component_ratio - 0.5).abs() < 1e-9);
    }

    #[test]
    fn hubs_vem_ordenados_por_grau_de_saida() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        let hubs = g.hubs(3);
        assert!(!hubs.is_empty());
        for par in hubs.windows(2) {
            assert!(par[0].out_degree >= par[1].out_degree);
        }
    }

    #[test]
    fn starters_sao_os_pontos_de_partida_do_main() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        assert!(g.starters().contains(&1));
        let relatorios = g.starter_depths();
        assert!(relatorios.iter().any(|r| r.from == 1 && r.reached > 0));
    }

    #[test]
    fn deck_vazio_produz_grafo_vazio_sem_panico() {
        let g = build(&Deck::default(), &CardDb::new());
        assert!(g.is_empty());
        let m = g.metrics();
        assert_eq!(m.node_count, 0);
        assert_eq!(m.edge_count, 0);
        assert!((m.largest_component_ratio - 0.0).abs() < 1e-9);
        assert!(g.reachable_from(1).is_empty());
    }

    #[test]
    fn carta_fora_do_grafo_nao_tem_vizinhos() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        assert!(g.successors(9999).is_empty());
        assert!(g.predecessors(9999).is_empty());
    }

    #[test]
    fn json_preserva_a_topologia_na_ida_e_volta() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        let texto = serde_json::to_string(&g).expect("serializa");
        let volta: DeckGraph = serde_json::from_str(&texto).expect("desserializa");
        assert_eq!(volta.nodes, g.nodes);
        assert_eq!(volta.edges, g.edges);
        // Os indices sao reconstruidos: sem isso o grafo voltaria mudo.
        assert_eq!(volta.successors(1), g.successors(1));
        assert_eq!(volta.reachable_from(1), g.reachable_from(1));
    }

    #[test]
    fn alvo_generico_demais_nao_vira_aresta() {
        let a = monstro(
            80,
            "Vago",
            "You can add 1 card from your Deck to your hand.",
        );
        let b = monstro(81, "Qualquer", "Nothing.");
        let mut deck = Deck::default();
        deck.main.extend([80, 81]);
        let db: CardDb = [a, b].into_iter().collect();
        let g = build(&deck, &db);
        assert!(g.successors(80).is_empty());
    }

    #[test]
    fn texto_vazio_nao_gera_aresta_nem_panico() {
        let a = monstro(90, "Mudo", "");
        let b = monstro(91, "Outro", "");
        let mut deck = Deck::default();
        deck.main.extend([90, 91]);
        let db: CardDb = [a, b].into_iter().collect();
        let g = build(&deck, &db);
        assert!(g.edges.is_empty());
        assert_eq!(g.isolated().len(), 2);
    }

    #[test]
    fn arestas_repetidas_sao_consolidadas_pela_maior_confianca() {
        // O mesmo par (origem, destino, tipo) nao pode aparecer duas vezes.
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        let mut vistas = BTreeSet::new();
        for e in &g.edges {
            assert!(
                vistas.insert((e.from, e.to, e.kind)),
                "aresta duplicada: {e:?}"
            );
        }
    }

    #[test]
    fn invocacao_do_extra_deck_tambem_e_acesso() {
        let chamador = monstro(
            100,
            "Portal",
            "You can Special Summon 1 Link monster from your Extra Deck.",
        );
        let link = Card {
            frame: Frame::Link,
            level: Some(2),
            desc: "2 monsters\nNothing.".into(),
            ..monstro(101, "Elo", "")
        };
        let mut deck = Deck::default();
        deck.main.push(100);
        deck.extra.push(101);
        let db: CardDb = [chamador, link].into_iter().collect();
        let g = build(&deck, &db);
        assert!(g.successors(100).contains(&101));
        let aresta = g
            .edges
            .iter()
            .find(|e| e.from == 100 && e.to == 101 && e.kind == EdgeKind::SpecialSummon)
            .expect("a aresta existe");
        assert_eq!(aresta.source, SourceZone::Extra);
    }

    #[test]
    fn arquetipo_entre_aspas_nao_vira_nome_exato() {
        // Konami escreve `1 non-Tuner "Blue-Eyes" monster`; ler isso como nome
        // exato nao casaria com carta nenhuma e o synchro pareceria morto.
        let tuner = com_arquetipo(monstro(110, "Pedra Branca", "Nothing."), "Olho-Azul");
        let corpo = com_arquetipo(monstro(111, "Dragao Azul", "Nothing."), "Olho-Azul");
        let synchro = Card {
            frame: Frame::Synchro,
            level: Some(9),
            desc: "1 Tuner + 1 or more non-Tuner \"Olho-Azul\" monsters\r\nNothing.".into(),
            ..com_arquetipo(monstro(112, "Dragao Espirito", ""), "Olho-Azul")
        };
        let mut deck = Deck::default();
        deck.main.extend([110, 111]);
        deck.extra.push(112);
        let db: CardDb = [tuner, corpo, synchro].into_iter().collect();
        let g = build(&deck, &db);
        assert!(g.successors(110).contains(&112));
        assert!(g.successors(111).contains(&112));
        assert!(g.extra_deck_reach().unreachable.is_empty());
    }

    #[test]
    fn nivel_com_ou_mais_alto_nao_e_igualdade() {
        let buscador = monstro(
            120,
            "Chamado dos Grandes",
            "You can add 1 Level 8 or higher Dragon monster from your Deck to your hand.",
        );
        let alto = Card {
            level: Some(10),
            ..monstro(121, "Dragao Dez", "Nothing.")
        };
        let exato = Card {
            level: Some(8),
            ..monstro(122, "Dragao Oito", "Nothing.")
        };
        let baixo = Card {
            level: Some(4),
            ..monstro(123, "Dragao Quatro", "Nothing.")
        };
        let mut deck = Deck::default();
        deck.main.extend([120, 121, 122, 123]);
        let db: CardDb = [buscador, alto, exato, baixo].into_iter().collect();
        let g = build(&deck, &db);
        assert_eq!(g.successors(120), BTreeSet::from([121, 122]));
    }

    #[test]
    fn metricas_resumem_o_grafo_inteiro() {
        let (deck, db) = cenario();
        let g = build(&deck, &db);
        let m = g.metrics();
        assert_eq!(m.node_count, 5);
        assert_eq!(m.edge_count, g.edges.len());
        assert!(m.largest_component_ratio > 0.0);
        assert!(serde_json::to_string(&m).is_ok());
    }
}
