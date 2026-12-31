//! # ygo-wasm
//!
//! A ponte entre o nucleo (`ygo-core`) e o JavaScript/TypeScript do front.
//!
//! A aposta arquitetural do projeto e que o site seja estatico: nao existe
//! backend, a simulacao de Monte Carlo roda no browser do usuario em
//! velocidade nativa. Este crate e o unico ponto onde Rust e JS se encostam,
//! e ele e deliberadamente fino — nao decide nada, so converte tipos.
//!
//! ## Como construir o pacote
//!
//! Precisa de Node e `wasm-pack` (`cargo install wasm-pack`):
//!
//! ```text
//! wasm-pack build crates/ygo-wasm --target web --out-dir ../../web/pkg --release
//! ```
//!
//! Use `--target web` para consumo direto por `<script type="module">` ou por
//! bundlers modernos (Vite, esbuild). Para Node use `--target nodejs`.
//!
//! O comando gera, em `web/pkg/`:
//!
//! - `ygo_wasm_bg.wasm` — o binario;
//! - `ygo_wasm.js` — o carregador;
//! - `ygo_wasm.d.ts` — **as definicoes TypeScript de tudo que esta aqui**,
//!   incluindo os `interface`/`type` gerados pela `tsify` a partir dos structs
//!   Rust deste arquivo.
//!
//! ## Como o front consome
//!
//! ```text
//! import init, { parseYdk, analyzeDeck, sampleHand, hypergeometric } from "./pkg/ygo_wasm.js";
//! import type { Deck, Card, DeckAnalysis } from "./pkg/ygo_wasm";
//!
//! await init();                               // carrega o .wasm uma vez
//!
//! const deck: Deck = parseYdk(textoDoArquivoYdk);
//! const ids = [...new Set([...deck.main, ...deck.extra, ...deck.side])];
//! const cards: Card[] = await buscarNaApi(ids);   // a rede e responsabilidade do JS
//!
//! const analise: DeckAnalysis = analyzeDeck({ deck, cards, iterations: 100000 });
//! //    ^ autocomplete e type-check completos, sem interface duplicada a mao
//! ```
//!
//! ## Tres avisos de integracao
//!
//! `analyzeDeck` e **sincrono**: ele segura a thread que o chamou ate acabar.
//! Medido no Chrome, deck de 40 cartas e 100 mil iteracoes: ~78 ms em release,
//! ~720 ms com o build de debug. 78 ms ja e mais de quatro frames perdidos, e
//! cresce linear nas iteracoes — carregue este modulo dentro de um Web Worker
//! e converse com ele por `postMessage`. Nunca use o build de debug no site.
//!
//! O nucleo entra aqui **sem a feature `parallel`**. O rayon dela depende de
//! `SharedArrayBuffer`, que exige cross-origin isolation (os cabecalhos COOP e
//! COEP), e isso nao se consegue no GitHub Pages. O numero acima e portanto de
//! uma thread so; se um dia o site sair de um host com cabecalhos proprios, da
//! para reavaliar.
//!
//! O crate nao faz rede nem I/O. Quem busca a carta na API do YGOPRODeck e o
//! JS, que passa a lista pronta para ca. Isso mantem o WASM puro e testavel,
//! e deixa o cache HTTP com quem sabe faze-lo.
//!
//! ## Erros
//!
//! Toda funcao falivel lanca uma excecao de JS comum, capturavel com
//! `try/catch`: erro do nucleo (`"linha 2: passcode invalido ..."`) ou erro de
//! desserializacao, quando o objeto que o JS passou nao casa com o tipo
//! esperado. Em TypeScript o segundo caso nao deveria acontecer; ele existe
//! para o JS sem tipos e para dado vindo de `fetch`.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use tsify::{Ts, Tsify};
use wasm_bindgen::prelude::*;

use ygo_core::{
    analysis, card, classify, condition, cooccurrence, deck as core_deck, dsl, graph, hypergeom,
    optimizer, overrides, simulation, vulnerability, ydk,
};

/// Iteracoes de Monte Carlo quando o chamador nao pede um numero.
///
/// Com 100 mil a margem de erro de 95% fica perto de 0.3 ponto percentual,
/// que e precisao de sobra para uma decisao de deckbuilding.
const DEFAULT_ITERATIONS: u32 = 100_000;

// ---------------------------------------------------------------------------
// Espelhos dos tipos do nucleo
// ---------------------------------------------------------------------------
//
// O nucleo deriva Serialize/Deserialize mas nao Tsify, e nao pode ser editado
// (e nem deveria: Tsify arrastaria wasm-bindgen para dentro de um crate que
// precisa continuar compilando para nativo sem dependencia de browser).
//
// Entao cada tipo que cruza a fronteira ganha um espelho aqui, com `Tsify`.
// O custo e a conversao abaixo; o ganho e que o `.d.ts` do pacote nasce do
// codigo Rust e nunca sai de sincronia com ele.
//
// Duas liberdades que os espelhos tomam de proposito:
//
// 1. Mapas viram vetores de pares. `BTreeMap` com `serde-wasm-bindgen` vira um
//    `Map` do JS, que nao sobrevive a `JSON.stringify`, nao e indexavel por
//    chave numerica e e desconfortavel no React. Um array de registros e mais
//    facil de ordenar e renderizar, que e o que o front vai fazer com isso.
// 2. Contagens sao `u32`, nao `usize`. `usize` vira BigInt no nativo e number
//    no wasm32; fixar `u32` da o mesmo tipo TS nos dois alvos e evita que o JS
//    precise lidar com BigInt em contador de carta.

/// A categoria maior da carta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "snake_case")]
pub enum Supertype {
    Monster,
    Spell,
    Trap,
}

/// A moldura da carta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "snake_case")]
pub enum Frame {
    Normal,
    Effect,
    Ritual,
    Fusion,
    Synchro,
    Xyz,
    Link,
    Pendulum,
    Spell,
    Trap,
    Token,
    Skill,
}

/// Atributo de um monstro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "UPPERCASE")]
pub enum Attribute {
    Dark,
    Light,
    Earth,
    Water,
    Fire,
    Wind,
    Divine,
}

/// O papel que a carta cumpre na mao inicial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Starter,
    Extender,
    // Alinhado com `Role::label()` do nucleo, que devolve "handtrap": sem
    // isto o site diria "hand_trap" e o CLI "handtrap" para o mesmo papel.
    #[serde(rename = "handtrap")]
    HandTrap,
    Boardbreaker,
    Consistency,
    Interaction,
    Garnet,
    Filler,
}

/// Uma carta, como o JS a entrega para ca.
///
/// Os campos opcionais sao `#[tsify(optional)]` para virarem `campo?: T` no
/// TypeScript em vez de `campo: T | null`: assim o objeto que vem da API do
/// YGOPRODeck, que simplesmente omite o que nao se aplica, entra sem
/// normalizacao previa.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Tsify)]
pub struct Card {
    pub id: u32,
    pub name: String,
    pub supertype: Supertype,
    pub frame: Frame,
    /// Texto de efeito. E a materia-prima da classificacao heuristica, entao
    /// uma carta sem `desc` e sempre classificada como filler.
    #[serde(default)]
    pub desc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub archetype: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub attribute: Option<Attribute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub race: Option<String>,
    /// Nivel, rank ou rating de link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub level: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub atk: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub def: Option<i32>,
    /// Quantas copias a banlist permite. Ausente significa ilimitado (3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub limit: Option<u8>,
}

/// Uma decklist: tres listas de passcodes, com as repeticoes preservadas.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Tsify)]
pub struct Deck {
    pub main: Vec<u32>,
    pub extra: Vec<u32>,
    pub side: Vec<u32>,
}

/// Quantas copias do main cumprem um papel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Tsify)]
pub struct RoleCount {
    pub role: Role,
    pub count: u32,
}

/// Um degrau da curva de niveis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Tsify)]
pub struct LevelCount {
    pub level: u8,
    pub count: u32,
}

/// Quantas cartas distintas aparecem em N copias.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Tsify)]
pub struct CopySpread {
    pub copies: u32,
    pub cards: u32,
}

/// Contagens estruturais do deck.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct Composition {
    pub main_size: u32,
    pub extra_size: u32,
    pub side_size: u32,
    pub monsters: u32,
    pub spells: u32,
    pub traps: u32,
    pub by_role: Vec<RoleCount>,
    pub level_curve: Vec<LevelCount>,
    pub copy_spread: Vec<CopySpread>,
}

/// Probabilidade de abrir com cada papel, jogando primeiro e por segundo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct OpeningOdds {
    pub role: Role,
    pub copies: u32,
    /// Mao de 5.
    pub going_first: f64,
    /// Mao de 6.
    pub going_second: f64,
}

/// O veredito da heuristica sobre uma carta, com a justificativa.
///
/// As razoes acompanham o veredito de proposito: a classificacao erra, e o
/// usuario precisa poder discordar sabendo o que disparou.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct CardClassification {
    pub card_id: u32,
    pub role: Role,
    /// De 0.0 a 1.0.
    pub confidence: f64,
    pub reasons: Vec<String>,
}

/// O relatorio completo de um deck. O tipo principal que o front consome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct DeckAnalysis {
    pub composition: Composition,
    pub opening: Vec<OpeningOdds>,
    /// Passcodes que o JS nao conseguiu resolver na API. Nao e erro: carta
    /// nova ou alt art cai aqui, e a analise segue com o resto.
    pub unknown_cards: Vec<u32>,
    pub classifications: Vec<CardClassification>,
}

/// A distribuicao hipergeometrica de uma compra, inteira.
///
/// Devolver a distribuicao completa em vez de so `atLeastOne` e barato (o deck
/// tem no maximo 60 cartas) e evita uma travessia da fronteira por barra de
/// grafico quando o front quiser desenhar o histograma.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct DrawOdds {
    pub population: u32,
    pub successes: u32,
    pub draws: u32,
    /// P(X >= 1): a pergunta que o usuario realmente faz.
    pub at_least_one: f64,
    /// Numero esperado de copias na mao.
    pub expected: f64,
    /// `exactly[k]` = P(X == k), para k de 0 ate min(copias, compradas).
    pub exactly: Vec<f64>,
    /// `at_least[k]` = P(X >= k), mesmo intervalo de k.
    pub at_least: Vec<f64>,
}

// ---------------------------------------------------------------------------
// Entradas das funcoes exportadas
// ---------------------------------------------------------------------------
//
// Cada funcao com mais de um argumento recebe um unico objeto em vez de uma
// lista posicional: o JS passa `{ deck, cards }` com nome, o TypeScript valida
// o objeto inteiro, e acrescentar um campo opcional depois nao quebra ninguem.

/// Pedido de analise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Tsify)]
pub struct AnalyzeRequest {
    pub deck: Deck,
    /// A base de cartas, buscada pelo JS. Cartas que nao estiverem aqui saem
    /// em `unknownCards`.
    pub cards: Vec<Card>,
    /// Iteracoes de Monte Carlo. Omitido, usa 100000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub iterations: Option<u32>,
    /// Correcoes manuais de papel, no formato `chave = papel` por linha.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub overrides: Option<String>,
}

/// Pedido de uma mao inicial.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct SampleHandRequest {
    /// Os passcodes do main deck, com repeticoes.
    pub deck: Vec<u32>,
    /// 5 jogando primeiro, 6 por segundo. Maior que o deck, compra o deck todo.
    pub hand_size: u32,
    /// Semente. E `u32` e nao `u64` porque `u64` atravessa a fronteira como
    /// BigInt, o que obrigaria o JS a escrever `123n`; o nucleo recebe este
    /// valor alargado. Para uma mao aleatoria de verdade, passe
    /// `Math.floor(Math.random() * 2 ** 32)`.
    pub seed: u32,
}

// ---------------------------------------------------------------------------
// Conversoes nucleo <-> espelho
// ---------------------------------------------------------------------------

impl From<card::Supertype> for Supertype {
    fn from(v: card::Supertype) -> Self {
        match v {
            card::Supertype::Monster => Self::Monster,
            card::Supertype::Spell => Self::Spell,
            card::Supertype::Trap => Self::Trap,
        }
    }
}

impl From<Supertype> for card::Supertype {
    fn from(v: Supertype) -> Self {
        match v {
            Supertype::Monster => Self::Monster,
            Supertype::Spell => Self::Spell,
            Supertype::Trap => Self::Trap,
        }
    }
}

impl From<card::Frame> for Frame {
    fn from(v: card::Frame) -> Self {
        match v {
            card::Frame::Normal => Self::Normal,
            card::Frame::Effect => Self::Effect,
            card::Frame::Ritual => Self::Ritual,
            card::Frame::Fusion => Self::Fusion,
            card::Frame::Synchro => Self::Synchro,
            card::Frame::Xyz => Self::Xyz,
            card::Frame::Link => Self::Link,
            card::Frame::Pendulum => Self::Pendulum,
            card::Frame::Spell => Self::Spell,
            card::Frame::Trap => Self::Trap,
            card::Frame::Token => Self::Token,
            card::Frame::Skill => Self::Skill,
        }
    }
}

impl From<Frame> for card::Frame {
    fn from(v: Frame) -> Self {
        match v {
            Frame::Normal => Self::Normal,
            Frame::Effect => Self::Effect,
            Frame::Ritual => Self::Ritual,
            Frame::Fusion => Self::Fusion,
            Frame::Synchro => Self::Synchro,
            Frame::Xyz => Self::Xyz,
            Frame::Link => Self::Link,
            Frame::Pendulum => Self::Pendulum,
            Frame::Spell => Self::Spell,
            Frame::Trap => Self::Trap,
            Frame::Token => Self::Token,
            Frame::Skill => Self::Skill,
        }
    }
}

impl From<card::Attribute> for Attribute {
    fn from(v: card::Attribute) -> Self {
        match v {
            card::Attribute::Dark => Self::Dark,
            card::Attribute::Light => Self::Light,
            card::Attribute::Earth => Self::Earth,
            card::Attribute::Water => Self::Water,
            card::Attribute::Fire => Self::Fire,
            card::Attribute::Wind => Self::Wind,
            card::Attribute::Divine => Self::Divine,
        }
    }
}

impl From<Attribute> for card::Attribute {
    fn from(v: Attribute) -> Self {
        match v {
            Attribute::Dark => Self::Dark,
            Attribute::Light => Self::Light,
            Attribute::Earth => Self::Earth,
            Attribute::Water => Self::Water,
            Attribute::Fire => Self::Fire,
            Attribute::Wind => Self::Wind,
            Attribute::Divine => Self::Divine,
        }
    }
}

impl From<classify::Role> for Role {
    fn from(v: classify::Role) -> Self {
        match v {
            classify::Role::Starter => Self::Starter,
            classify::Role::Extender => Self::Extender,
            classify::Role::HandTrap => Self::HandTrap,
            classify::Role::Boardbreaker => Self::Boardbreaker,
            classify::Role::Consistency => Self::Consistency,
            classify::Role::Interaction => Self::Interaction,
            classify::Role::Garnet => Self::Garnet,
            classify::Role::Filler => Self::Filler,
        }
    }
}

impl Role {
    /// Reconstroi o papel a partir do rotulo textual.
    ///
    /// A analise do nucleo devolve `by_role` e `OpeningOdds::role` como
    /// `String` (o `Role::label()` dele), nao como enum. Converter de volta
    /// aqui e o que permite ao TypeScript ver uma uniao fechada
    /// `"starter" | "extender" | ...` em vez de um `string` qualquer, que e
    /// justamente a diferenca entre um `switch` exaustivo e um bug silencioso
    /// no front.
    fn from_label(label: &str) -> Option<Self> {
        Some(match label {
            "starter" => Self::Starter,
            "extender" => Self::Extender,
            "handtrap" => Self::HandTrap,
            "boardbreaker" => Self::Boardbreaker,
            "consistency" => Self::Consistency,
            "interaction" => Self::Interaction,
            "garnet" => Self::Garnet,
            "filler" => Self::Filler,
            _ => return None,
        })
    }
}

impl From<card::Card> for Card {
    fn from(c: card::Card) -> Self {
        Self {
            id: c.id,
            name: c.name,
            supertype: c.supertype.into(),
            frame: c.frame.into(),
            desc: c.desc,
            archetype: c.archetype,
            attribute: c.attribute.map(Into::into),
            race: c.race,
            level: c.level,
            atk: c.atk,
            def: c.def,
            limit: c.limit,
        }
    }
}

impl From<Card> for card::Card {
    fn from(c: Card) -> Self {
        Self {
            id: c.id,
            name: c.name,
            supertype: c.supertype.into(),
            frame: c.frame.into(),
            desc: c.desc,
            archetype: c.archetype,
            attribute: c.attribute.map(Into::into),
            race: c.race,
            level: c.level,
            atk: c.atk,
            def: c.def,
            limit: c.limit,
        }
    }
}

impl From<core_deck::Deck> for Deck {
    fn from(d: core_deck::Deck) -> Self {
        Self {
            main: d.main,
            extra: d.extra,
            side: d.side,
        }
    }
}

impl From<Deck> for core_deck::Deck {
    fn from(d: Deck) -> Self {
        Self {
            main: d.main,
            extra: d.extra,
            side: d.side,
        }
    }
}

/// Converte a analise do nucleo para o espelho.
///
/// Nao e um `From` porque pode falhar: um rotulo de papel desconhecido vindo
/// do nucleo e um descasamento entre os dois crates, e e melhor gritar do que
/// inventar um `Role` plausivel e mentir para o usuario.
fn analysis_to_wasm(a: analysis::DeckAnalysis) -> Result<DeckAnalysis, String> {
    let c = a.composition;

    let mut by_role = Vec::with_capacity(c.by_role.len());
    for (label, count) in c.by_role {
        by_role.push(RoleCount {
            role: role_or_err(&label)?,
            count: count as u32,
        });
    }

    let composition = Composition {
        main_size: c.main_size as u32,
        extra_size: c.extra_size as u32,
        side_size: c.side_size as u32,
        monsters: c.monsters as u32,
        spells: c.spells as u32,
        traps: c.traps as u32,
        by_role,
        level_curve: c
            .level_curve
            .into_iter()
            .map(|(level, count)| LevelCount {
                level,
                count: count as u32,
            })
            .collect(),
        copy_spread: c
            .copy_spread
            .into_iter()
            .map(|(copies, cards)| CopySpread {
                copies: copies as u32,
                cards: cards as u32,
            })
            .collect(),
    };

    let mut opening = Vec::with_capacity(a.opening.len());
    for o in a.opening {
        opening.push(OpeningOdds {
            role: role_or_err(&o.role)?,
            copies: o.copies as u32,
            going_first: o.going_first,
            going_second: o.going_second,
        });
    }

    let classifications = a
        .classifications
        .into_iter()
        .map(|(card_id, c)| CardClassification {
            card_id,
            role: c.role.into(),
            confidence: c.confidence,
            reasons: c.reasons,
        })
        .collect();

    Ok(DeckAnalysis {
        composition,
        opening,
        unknown_cards: a.unknown_cards,
        classifications,
    })
}

fn role_or_err(label: &str) -> Result<Role, String> {
    Role::from_label(label).ok_or_else(|| format!("papel desconhecido vindo do nucleo: {label:?}"))
}

// ---------------------------------------------------------------------------
// A API exportada
// ---------------------------------------------------------------------------
//
// Cada funcao vem em duas camadas: um `*_impl` em Rust puro, que e o que os
// testes exercitam, e uma casca `#[wasm_bindgen]` que so traduz tipos. A
// separacao existe porque `Ts<T>` so pode ser construido a partir de um
// `JsValue`, e nao ha JsValue sem um runtime JS — sem as camadas, nada aqui
// seria testavel fora do browser.
//
// A casca usa `Ts<T>` em vez de `#[tsify(into_wasm_abi, from_wasm_abi)]`: os
// atributos foram depreciados na tsify 0.5 porque movem a desserializacao
// para dentro da fronteira do wasm-bindgen, que nao sabe falhar — um objeto
// malformado vindo do JS vira `throw_str`, que nao roda destrutor e vaza tudo
// que estava vivo. Com `Ts<T>` a desserializacao acontece dentro da funcao,
// como um `Result` comum. O TypeScript gerado e identico nos dois casos.

/// A versao do crate, para o front poder mostrar qual WASM esta carregado.
#[wasm_bindgen(js_name = version)]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn parse_ydk_impl(input: &str) -> Result<Deck, String> {
    ydk::parse(input).map(Into::into).map_err(|e| e.to_string())
}

/// Interpreta o conteudo de um arquivo `.ydk`.
///
/// Erro de parsing vira excecao no JS com a mensagem do nucleo, que ja traz o
/// numero da linha.
#[wasm_bindgen(js_name = parseYdk)]
pub fn parse_ydk(input: &str) -> Result<Ts<Deck>, JsError> {
    let deck = parse_ydk_impl(input).map_err(|e| JsError::new(&e))?;
    Ok(deck.into_ts()?)
}

fn to_ydk_impl(deck: Deck) -> String {
    ydk::to_ydk(&deck.into())
}

/// Serializa um deck de volta para `.ydk`, para o usuario baixar o arquivo.
#[wasm_bindgen(js_name = toYdk)]
pub fn to_ydk(deck: Ts<Deck>) -> Result<String, JsError> {
    Ok(to_ydk_impl(deck.to_rust()?))
}

fn analyze_impl(request: AnalyzeRequest) -> Result<DeckAnalysis, String> {
    let db: ygo_core::CardDb = request.cards.into_iter().map(card::Card::from).collect();

    let deck: core_deck::Deck = request.deck.into();
    let iterations = request.iterations.unwrap_or(DEFAULT_ITERATIONS) as usize;

    // Aqui o erro e `String` e nao `JsError`, entao nao da para reusar
    // `ler_overrides`; o caminho e o mesmo.
    let papeis = match request.overrides.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => overrides::parse(t).map_err(|e| e.to_string())?,
        _ => ygo_core::overrides::Overrides::new(),
    };

    let result =
        analysis::analyze_with(&deck, &db, iterations, &papeis).map_err(|e| e.to_string())?;
    analysis_to_wasm(result)
}

/// Analisa um deck de ponta a ponta: composicao, papeis e odds de abertura.
///
/// Sincrono e caro — veja o aviso sobre Web Worker na documentacao do modulo.
#[wasm_bindgen(js_name = analyzeDeck)]
pub fn analyze_deck(request: Ts<AnalyzeRequest>) -> Result<Ts<DeckAnalysis>, JsError> {
    let analysis = analyze_impl(request.to_rust()?).map_err(|e| JsError::new(&e))?;
    Ok(analysis.into_ts()?)
}

fn sample_hand_impl(request: SampleHandRequest) -> Vec<u32> {
    simulation::sample_hand(
        &request.deck,
        request.hand_size as usize,
        u64::from(request.seed),
    )
}

/// Sorteia uma mao inicial. Alimenta o simulador visual de mao.
///
/// Deterministico para uma dada semente: a mesma semente devolve a mesma mao,
/// o que deixa um bug reproduzivel e permite compartilhar o link de uma mao.
#[wasm_bindgen(js_name = sampleHand)]
pub fn sample_hand(request: Ts<SampleHandRequest>) -> Result<Vec<u32>, JsError> {
    Ok(sample_hand_impl(request.to_rust()?))
}

fn hypergeometric_impl(population: u32, copies: u32, draws: u32) -> Result<DrawOdds, String> {
    let draw = hypergeom::Draw::new(population as usize, copies as usize, draws as usize)
        .map_err(|e| e.to_string())?;

    let top = draw.successes.min(draw.draws);

    Ok(DrawOdds {
        population: draw.population as u32,
        // `successes` pode ter sido truncado pelo nucleo se o chamador pedir
        // mais copias do que o deck tem; devolver o valor efetivo evita que o
        // front mostre um numero que nao foi o usado na conta.
        successes: draw.successes as u32,
        draws: draw.draws as u32,
        at_least_one: draw.at_least(1),
        expected: draw.expected(),
        exactly: (0..=top).map(|k| draw.exactly(k)).collect(),
        at_least: (0..=top).map(|k| draw.at_least(k)).collect(),
    })
}

/// A distribuicao hipergeometrica exata de uma compra.
///
/// `population` e o tamanho do deck, `copies` quantas copias do que voce quer
/// existem nele e `draws` quantas cartas voce compra. Exato, sem simulacao:
/// e a resposta certa para "pelo menos N copias de uma carta so".
#[wasm_bindgen(js_name = hypergeometric)]
pub fn hypergeometric(population: u32, copies: u32, draws: u32) -> Result<Ts<DrawOdds>, JsError> {
    let odds = hypergeometric_impl(population, copies, draws).map_err(|e| JsError::new(&e))?;
    Ok(odds.into_ts()?)
}

// ---------------------------------------------------------------------------
// Testes
// ---------------------------------------------------------------------------
//
// Rodam no alvo nativo (`cargo test -p ygo-wasm`). O que eles cobrem e a
// conversao entre os tipos do nucleo e os espelhos, que e onde mora o risco
// real deste crate: um campo trocado numa das dezenas de linhas de `match`
// passaria despercebido ate o front mostrar numero errado.
//
// O que NAO da para testar aqui e a travessia da fronteira JS: isso exigiria
// `wasm-bindgen-test` e um browser ou Node.

// --- importacao de decklists de terceiros ---

/// O que a importacao precisa que o JS busque antes de resolver.
///
/// A etapa existe porque o nucleo nao faz I/O: quem busca as cartas e o JS,
/// e ele so sabe o que buscar depois que o texto foi interpretado.
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct ImportInfo {
    /// "ydk", "tabletop_json" ou "text_list".
    pub format: String,
    /// Descricao do formato, pronta para exibir.
    pub label: String,
    /// Passcodes citados.
    pub ids: Vec<u32>,
    /// Nomes citados, que precisam ser buscados por nome.
    pub names: Vec<String>,
    /// Total de cartas, contando copias.
    pub total: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    pub text: String,
    pub cards: Vec<Card>,
}

/// Uma observacao da importacao.
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct ImportNote {
    /// Tipo da observacao, para a interface decidir o destaque.
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    pub deck: Deck,
    pub format: String,
    pub label: String,
    pub notes: Vec<ImportNote>,
}

fn rotulo_do_formato(f: ygo_core::import::Format) -> (String, String) {
    let slug = match f {
        ygo_core::import::Format::Ydk => "ydk",
        ygo_core::import::Format::TabletopJson => "tabletop_json",
        ygo_core::import::Format::TextList => "text_list",
    };
    (slug.to_string(), f.label().to_string())
}

fn nota_para_wasm(n: &ygo_core::import::Note) -> ImportNote {
    use ygo_core::import::Note as N;
    let kind = match n {
        N::SectionsIgnored { .. } => "sections_ignored",
        N::SideIndistinguishable { .. } => "side_indistinguishable",
        N::NameNotFound { .. } => "name_not_found",
        N::IdNotFound { .. } => "id_not_found",
        N::ZoneCorrected { .. } => "zone_corrected",
    };
    ImportNote {
        kind: kind.to_string(),
        message: n.message(),
    }
}

/// Interpreta a decklist e diz o que precisa ser buscado.
///
/// Aceita `.ydk`, o JSON do Tabletop Simulator e a lista textual do
/// YGOPRODeck; o formato e detectado pelo conteudo.
#[wasm_bindgen(js_name = inspectImport)]
pub fn inspect_import(text: &str) -> Result<Ts<ImportInfo>, JsError> {
    let imp = ygo_core::import::parse(text).ok_or_else(|| {
        JsError::new(
            "nao reconheci o formato. Cole um .ydk, o JSON do Tabletop Simulator \
             ou a lista textual do YGOPRODeck.",
        )
    })?;
    let (format, label) = rotulo_do_formato(imp.format);
    Ok(ImportInfo {
        format,
        label,
        ids: ygo_core::import::ids(&imp),
        names: ygo_core::import::names(&imp),
        total: imp.total() as u32,
    }
    .into_ts()?)
}

/// Resolve a decklist contra as cartas que o JS buscou.
#[wasm_bindgen(js_name = importDeck)]
pub fn import_deck(request: Ts<ImportRequest>) -> Result<Ts<ImportOutcome>, JsError> {
    let req = request.to_rust()?;
    let imp = ygo_core::import::parse(&req.text)
        .ok_or_else(|| JsError::new("nao reconheci o formato da decklist"))?;

    let db: ygo_core::CardDb = req.cards.into_iter().map(card::Card::from).collect();
    let resolvido = ygo_core::import::resolve(&imp, &db);

    let (format, label) = rotulo_do_formato(resolvido.format);
    Ok(ImportOutcome {
        deck: resolvido.deck.into(),
        format,
        label,
        notes: resolvido.notes.iter().map(nota_para_wasm).collect(),
    }
    .into_ts()?)
}

// --- grafo de dependencias ---

/// Uma carta como no do grafo.
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct GraphNode {
    pub id: u32,
    pub name: String,
    /// "main", "extra" ou "side".
    pub zone: String,
    pub copies: u32,
    pub frame: Frame,
    pub supertype: Supertype,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub archetype: Option<String>,
    pub role: Role,
    pub out_degree: u32,
    pub in_degree: u32,
}

/// Uma aresta dirigida: `from` da acesso a `to`.
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct GraphEdge {
    pub from: u32,
    pub to: u32,
    /// "search", "special_summon", "send_to_gy", "set" ou "material".
    pub kind: String,
    /// O mesmo, em portugues, pronto para exibir.
    pub kind_label: String,
    /// De onde o efeito tira a carta: "deck", "hand", "graveyard", "extra"
    /// ou "material".
    pub source: String,
    /// Quao confiavel e a inferencia, de 0 a 1.
    pub confidence: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct GraphHub {
    pub id: u32,
    pub name: String,
    pub out_degree: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct GraphMetricsView {
    pub node_count: u32,
    pub edge_count: u32,
    /// Cartas sem nenhuma ligacao: nem buscam nem sao buscadas.
    pub isolated: Vec<u32>,
    /// As cartas com maior grau de saida: o motor do deck.
    pub hubs: Vec<GraphHub>,
    pub component_count: u32,
    /// Fracao das cartas que estao no maior componente conexo.
    pub largest_component_ratio: f64,
    /// Cartas do extra deck que o main consegue alcancar, e as que nao.
    pub extra_reachable: Vec<u32>,
    pub extra_unreachable: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct DeckGraphView {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    /// Passcodes do deck que nao estavam na base.
    pub unknown: Vec<u32>,
    pub metrics: GraphMetricsView,
    /// Pares medidos num corpus, separados das arestas de acesso.
    pub measured: Vec<MeasuredView>,
    /// Procedencia da tabela, para a tela poder dizer de onde isto saiu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub corpus: Option<CorpusView>,
}

/// Um par medido, como o site desenha.
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredView {
    pub a: u32,
    pub b: u32,
    pub lift: f64,
    pub q_value: f64,
    pub decks_both: u32,
}

/// De onde vieram os numeros medidos.
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct CorpusView {
    pub size: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub label: Option<String>,
    pub pairs_tested: u32,
    pub max_q: f64,
    pub min_lift: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct GraphRequest {
    pub deck: Deck,
    pub cards: Vec<Card>,
    /// Correcoes manuais de papel, no formato `chave = papel` por linha.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub overrides: Option<String>,
    /// Tabela de sinergia exportada pelo CLI, ja passada por `JSON.parse`.
    ///
    /// Estrutura, e nao texto, para nao arrastar `serde_json` para dentro do
    /// wasm so para reler o que o navegador ja leu. A validacao de versao
    /// continua aqui, no Rust, e nao do lado do site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub synergy: Option<SynergyTableInput>,
}

/// A tabela como ela chega do arquivo.
///
/// Os nomes sao os que `ygo sinergia --exportar` grava, em snake_case, e nao
/// os camelCase do resto desta API. Isto aqui nao e API do site: e o esquema
/// de um arquivo que outro programa escreveu, e renomear de um lado so foi
/// exatamente o bug que `tabela_do_core_e_lida_aqui` existe para pegar.
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
pub struct SynergyTableInput {
    pub version: u32,
    pub corpus_size: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub corpus_label: Option<String>,
    pub cards_considered: u32,
    pub pairs_tested: u32,
    pub max_q: f64,
    pub min_lift: f64,
    pub pairs: Vec<MeasuredLinkFile>,
}

/// Um par como ele esta no arquivo.
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
pub struct MeasuredLinkFile {
    pub a: u32,
    pub b: u32,
    pub lift: f64,
    pub q_value: f64,
    pub decks_both: usize,
}

/// Converte a tabela recebida, recusando o que nao entende.
///
/// Recusar e melhor que adivinhar: uma tabela de versao futura pode ter
/// outro significado para os mesmos campos, e desenhar sinergia errada e
/// pior que nao desenhar nenhuma.
fn ler_sinergia(
    bruto: &Option<SynergyTableInput>,
) -> Result<Option<cooccurrence::SynergyTable>, String> {
    let Some(t) = bruto else { return Ok(None) };
    if t.version != cooccurrence::TABLE_VERSION {
        return Err(format!(
            "tabela de sinergia na versao {}; esta build le a versao {}. \
             Gere de novo com `ygo sinergia --exportar`.",
            t.version,
            cooccurrence::TABLE_VERSION
        ));
    }
    Ok(Some(cooccurrence::SynergyTable {
        version: t.version,
        corpus_size: t.corpus_size as usize,
        corpus_label: t.corpus_label.clone(),
        cards_considered: t.cards_considered as usize,
        pairs_tested: t.pairs_tested as usize,
        max_q: t.max_q,
        min_lift: t.min_lift,
        pairs: t
            .pairs
            .iter()
            .map(|p| cooccurrence::MeasuredLink {
                a: p.a,
                b: p.b,
                lift: p.lift,
                q_value: p.q_value,
                decks_both: p.decks_both,
            })
            .collect(),
    }))
}

fn zone_slug(z: core_deck::Zone) -> &'static str {
    match z {
        core_deck::Zone::Main => "main",
        core_deck::Zone::Extra => "extra",
        core_deck::Zone::Side => "side",
    }
}

fn edge_kind_slug(k: graph::EdgeKind) -> &'static str {
    match k {
        graph::EdgeKind::Search => "search",
        graph::EdgeKind::SpecialSummon => "special_summon",
        graph::EdgeKind::SendToGy => "send_to_gy",
        graph::EdgeKind::Set => "set",
        graph::EdgeKind::Material => "material",
    }
}

fn source_slug(s: graph::SourceZone) -> &'static str {
    match s {
        graph::SourceZone::Deck => "deck",
        graph::SourceZone::Hand => "hand",
        graph::SourceZone::Graveyard => "graveyard",
        graph::SourceZone::Extra => "extra",
        graph::SourceZone::Material => "material",
    }
}

/// Monta o grafo de dependencias do deck.
///
/// Sincrono e caro como a analise: roda no Web Worker, nao na thread principal.
#[wasm_bindgen(js_name = buildGraph)]
pub fn build_graph(request: Ts<GraphRequest>) -> Result<Ts<DeckGraphView>, JsError> {
    let req = request.to_rust()?;
    let db: ygo_core::CardDb = req.cards.into_iter().map(card::Card::from).collect();
    let deck: core_deck::Deck = req.deck.into();

    let papeis = ler_overrides(&req.overrides)?;
    let tabela = ler_sinergia(&req.synergy).map_err(|e| JsError::new(&e))?;
    let g = match &tabela {
        Some(t) => graph::build_with_synergy(&deck, &db, &papeis, t),
        None => graph::build_with(&deck, &db, &papeis),
    };
    let m = g.metrics();

    Ok(DeckGraphView {
        measured: g
            .measured
            .iter()
            .map(|p| MeasuredView {
                a: p.a,
                b: p.b,
                lift: p.lift,
                q_value: p.q_value,
                decks_both: p.decks_both as u32,
            })
            .collect(),
        corpus: tabela.as_ref().map(|t| CorpusView {
            size: t.corpus_size as u32,
            label: t.corpus_label.clone(),
            pairs_tested: t.pairs_tested as u32,
            max_q: t.max_q,
            min_lift: t.min_lift,
        }),
        nodes: g
            .nodes
            .iter()
            .map(|n| GraphNode {
                id: n.id,
                name: n.name.clone(),
                zone: zone_slug(n.zone).to_string(),
                copies: n.copies as u32,
                frame: n.frame.into(),
                supertype: n.supertype.into(),
                archetype: n.archetype.clone(),
                role: n.role.into(),
                out_degree: n.out_degree as u32,
                in_degree: n.in_degree as u32,
            })
            .collect(),
        edges: g
            .edges
            .iter()
            .map(|e| GraphEdge {
                from: e.from,
                to: e.to,
                kind: edge_kind_slug(e.kind).to_string(),
                kind_label: e.kind.label().to_string(),
                source: source_slug(e.source).to_string(),
                confidence: e.confidence,
                reason: e.reason.clone(),
            })
            .collect(),
        unknown: g.unknown.clone(),
        metrics: GraphMetricsView {
            node_count: m.node_count as u32,
            edge_count: m.edge_count as u32,
            isolated: m.isolated.clone(),
            hubs: m
                .hubs
                .iter()
                .map(|h| GraphHub {
                    id: h.id,
                    name: h.name.clone(),
                    out_degree: h.out_degree as u32,
                })
                .collect(),
            component_count: m.components.len() as u32,
            largest_component_ratio: m.largest_component_ratio,
            extra_reachable: m.extra_reach.reachable.iter().copied().collect(),
            extra_unreachable: m.extra_reach.unreachable.iter().copied().collect(),
        },
    }
    .into_ts()?)
}

// --- vulnerabilidade ---

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct FailurePointView {
    pub card: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub name: Option<String>,
    pub copies: u32,
    /// P(a mao para de funcionar sem esta carta | a mao funcionava).
    pub dependency: f64,
    pub playable_hands: u32,
    pub broken_hands: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct HandTrapImpactView {
    /// "ash", "droll", "nibiru" ou "imperm".
    pub handtrap: String,
    pub label: String,
    /// "breaks" (a mao para de funcionar) ou "exposes" (funciona, mas o board
    /// fica sujeito a ser varrido).
    pub kind: String,
    pub ratio_of_playable: f64,
    pub share_of_all_hands: f64,
    pub affected_hands: u32,
    /// A aproximacao usada, em uma frase.
    pub model: String,
    /// Quando o numero e teto e nao estimativa.
    ///
    /// Vem calculado daqui de proposito: o criterio e sutil — acontece quando
    /// a condicao de mao jogavel depende do grupo que a handtrap ataca, e
    /// entao remover o grupo inteiro quebra por definicao. Deixar o site
    /// reimplementar o limiar seria duas fontes de verdade para a mesma regra.
    pub is_ceiling: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct NormalSummonView {
    pub cards: Vec<u32>,
    pub competing_copies: u32,
    pub hand_size: u32,
    pub chance_none: f64,
    pub chance_exactly_one: f64,
    pub chance_two_or_more: f64,
    pub expected_in_hand: f64,
    pub expected_dead_copies: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct VulnerabilityView {
    /// A condicao medida, normalizada — serve de legenda para todo o resto.
    pub combo: String,
    pub playable_rate: f64,
    pub failure_points: Vec<FailurePointView>,
    pub handtraps: Vec<HandTrapImpactView>,
    pub normal_summon: NormalSummonView,
    pub iterations: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct VulnerabilityRequest {
    pub deck: Deck,
    pub cards: Vec<Card>,
    /// Condicao de "mao jogavel" na DSL. Omitida, usa `starter >= 1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub combo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub iterations: Option<u32>,
    /// Correcoes manuais de papel, no formato `chave = papel` por linha.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub overrides: Option<String>,
}

fn handtrap_slug(h: vulnerability::HandTrap) -> &'static str {
    match h {
        vulnerability::HandTrap::Ash => "ash",
        vulnerability::HandTrap::Droll => "droll",
        vulnerability::HandTrap::Nibiru => "nibiru",
        vulnerability::HandTrap::Imperm => "imperm",
    }
}

fn impact_slug(k: vulnerability::ImpactKind) -> &'static str {
    match k {
        vulnerability::ImpactKind::Breaks => "breaks",
        vulnerability::ImpactKind::Exposes => "exposes",
    }
}

/// Mede de que o deck morre: dependencia de carta unica, handtraps do
/// oponente e disputa pela Normal Summon.
///
/// Sincrono e caro como a analise: roda no Web Worker.
#[wasm_bindgen(js_name = analyzeVulnerability)]
pub fn analyze_vulnerability(
    request: Ts<VulnerabilityRequest>,
) -> Result<Ts<VulnerabilityView>, JsError> {
    let req = request.to_rust()?;
    let db: ygo_core::CardDb = req.cards.into_iter().map(card::Card::from).collect();
    let deck: core_deck::Deck = req.deck.into();
    let papeis = ler_overrides(&req.overrides)?;
    let (grupos, _) = analysis::groups_from_roles_with(&deck, &db, &papeis);

    let combo = match req.combo.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => {
            dsl::parse(t).map_err(|e| JsError::new(&format!("combo invalido: {e}")))?
        }
        _ => condition::Condition::at_least("starter", 1),
    };

    let iterations = req.iterations.unwrap_or(DEFAULT_ITERATIONS) as usize;
    let cfg = vulnerability::VulnerabilityConfig::default().with_simulation(
        simulation::SimulationConfig {
            iterations,
            ..simulation::SimulationConfig::default()
        },
    );

    let r = vulnerability::analyze_vulnerability(&deck, &db, &grupos, &combo, &cfg)
        .map_err(|e| JsError::new(&e.to_string()))?;

    Ok(VulnerabilityView {
        combo: dsl::to_string(&combo),
        playable_rate: r.playable_rate,
        failure_points: r
            .failure_points
            .iter()
            .map(|f| FailurePointView {
                card: f.card,
                name: f.name.clone(),
                copies: f.copies as u32,
                dependency: f.dependency,
                playable_hands: f.playable_hands as u32,
                broken_hands: f.broken_hands as u32,
            })
            .collect(),
        handtraps: r
            .handtraps
            .iter()
            .map(|h| HandTrapImpactView {
                handtrap: handtrap_slug(h.handtrap).to_string(),
                label: h.label.clone(),
                kind: impact_slug(h.kind).to_string(),
                ratio_of_playable: h.ratio_of_playable,
                share_of_all_hands: h.share_of_all_hands,
                affected_hands: h.affected_hands as u32,
                model: h.model.clone(),
                is_ceiling: h.ratio_of_playable >= 0.999,
            })
            .collect(),
        normal_summon: NormalSummonView {
            cards: r.normal_summon.cards.clone(),
            competing_copies: r.normal_summon.competing_copies as u32,
            hand_size: r.normal_summon.hand_size as u32,
            chance_none: r.normal_summon.chance_none,
            chance_exactly_one: r.normal_summon.chance_exactly_one,
            chance_two_or_more: r.normal_summon.chance_two_or_more,
            expected_in_hand: r.normal_summon.expected_in_hand,
            expected_dead_copies: r.normal_summon.expected_dead_copies,
        },
        iterations: iterations as u32,
    }
    .into_ts()?)
}

// --- validacao de combo ---

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct ComboCheck {
    pub ok: bool,
    /// A condicao reescrita na forma canonica, quando valida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub normalized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub error: Option<String>,
}

/// Os nomes de grupo que uma condicao pode citar.
///
/// Vem daqui para o site nao manter a sua propria lista: um papel novo no
/// nucleo aparece na ajuda sem ninguem lembrar de copiar.
#[wasm_bindgen(js_name = comboGroups)]
pub fn combo_groups() -> Vec<String> {
    classify::Role::ALL
        .iter()
        .map(|r| r.label().to_string())
        .collect()
}

/// A logica de [`check_combo`], separada da ponte.
///
/// Fica a parte porque `Ts<T>` serializa via wasm-bindgen e nao roda em alvo
/// nativo: so desta forma o comportamento pode ser testado por `cargo test`,
/// sem navegador no meio.
fn checar_combo(text: &str) -> ComboCheck {
    let texto = text.trim();
    if texto.is_empty() {
        return ComboCheck {
            ok: false,
            normalized: None,
            error: Some("escreva uma condicao, por exemplo \"starter >= 1\"".to_string()),
        };
    }

    let cond = match dsl::parse(texto) {
        Ok(c) => c,
        Err(e) => {
            return ComboCheck {
                ok: false,
                normalized: None,
                error: Some(e.to_string()),
            };
        }
    };

    // Um GroupSet vazio com todos os papeis: so os nomes importam aqui.
    let mut grupos = condition::GroupSet::new();
    for r in classify::Role::ALL {
        grupos.insert(r.label(), []);
    }

    if let Err(e) = cond.validate(&grupos) {
        return ComboCheck {
            ok: false,
            normalized: None,
            error: Some(e.to_string()),
        };
    }

    ComboCheck {
        ok: true,
        normalized: Some(dsl::to_string(&cond)),
        error: None,
    }
}

/// Confere uma condicao da DSL sem rodar simulacao nenhuma.
///
/// Serve para dar resposta imediata enquanto a pessoa digita: analisar custa
/// centenas de milhares de maos, validar custa um parse.
#[wasm_bindgen(js_name = checkCombo)]
pub fn check_combo(text: &str) -> Result<Ts<ComboCheck>, JsError> {
    Ok(checar_combo(text).into_ts()?)
}

// --- otimizador ---

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct TermDeltaView {
    pub label: String,
    /// Positivo quando o termo e maximizado, negativo quando minimizado.
    pub weight: f64,
    pub before: f64,
    pub after: f64,
    pub delta: f64,
    pub margin: f64,
    /// `|delta| > margin`: sobreviveu ao ruido de Monte Carlo.
    pub significant: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct SwapView {
    pub remove: u32,
    pub remove_name: String,
    pub add: u32,
    pub add_name: String,
    pub score_before: f64,
    pub score_after: f64,
    pub score_delta: f64,
    pub score_margin: f64,
    pub significant: bool,
    pub iterations: u32,
    pub terms: Vec<TermDeltaView>,
    /// Grupos do objetivo que a troca zera. Vazio no caso comum.
    pub emptied_groups: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct ObjectiveTermView {
    pub label: String,
    /// "maximize" ou "minimize".
    pub direction: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationView {
    pub objective: Vec<ObjectiveTermView>,
    pub steps: Vec<SwapView>,
    pub initial_score: f64,
    pub final_score: f64,
    pub score_delta: f64,
    /// "no_improvement", "within_noise", "step_limit" ou "no_candidates".
    pub stopped_because: String,
    pub stop_label: String,
    /// `true` quando trocas que zerariam um grupo do objetivo foram
    /// descartadas em silencio — sem isto, parar cedo parece defeito.
    pub blocked_by_emptying: bool,
    pub final_main: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct OptimizeRequest {
    pub deck: Deck,
    pub cards: Vec<Card>,
    /// Condicoes a maximizar, na DSL. Vazio junto com `minimize` usa o
    /// objetivo padrao: abrir com starter e nao comprar garnet.
    #[serde(default)]
    pub maximize: Vec<String>,
    #[serde(default)]
    pub minimize: Vec<String>,
    /// Inclui o side deck entre as candidatas a entrar.
    #[serde(default)]
    pub include_side: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub steps: Option<u32>,
    /// Aceita trocas que zeram um grupo do objetivo.
    #[serde(default)]
    pub allow_emptying: bool,
    /// Perfil barato. O site usa `true`: o navegador roda sem rayon.
    #[serde(default)]
    pub fast: bool,
    /// Correcoes manuais de papel, no formato `chave = papel` por linha.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub overrides: Option<String>,
}

/// Le as correcoes de papel que vieram na requisicao.
///
/// Um erro aqui vira excecao de JS de proposito: diferente do combo, que o
/// site valida a cada tecla, as correcoes chegam ja conferidas por
/// `checkOverrides`. Se passou errado, e defeito, nao digitacao.
fn ler_overrides(texto: &Option<String>) -> Result<ygo_core::overrides::Overrides, JsError> {
    match texto.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => overrides::parse(t).map_err(|e| JsError::new(&e.to_string())),
        _ => Ok(ygo_core::overrides::Overrides::new()),
    }
}

fn stop_slug(s: optimizer::StopReason) -> &'static str {
    match s {
        optimizer::StopReason::NoImprovement => "no_improvement",
        optimizer::StopReason::WithinNoise => "within_noise",
        optimizer::StopReason::StepLimit => "step_limit",
        optimizer::StopReason::NoCandidates => "no_candidates",
    }
}

fn stop_label(s: optimizer::StopReason) -> &'static str {
    match s {
        optimizer::StopReason::NoImprovement => "nenhuma troca vizinha melhorou o score",
        optimizer::StopReason::WithinNoise => "o ganho restante não se distingue do ruído",
        optimizer::StopReason::StepLimit => "bateu no teto de trocas",
        optimizer::StopReason::NoCandidates => "não sobrou troca legal",
    }
}

/// Procura trocas de uma copia que melhorem a consistencia.
///
/// E a operacao mais cara da ferramenta: avalia centenas de variantes por
/// passo. Roda no Web Worker, e o site pede o perfil `fast`.
#[wasm_bindgen(js_name = optimizeDeck)]
pub fn optimize_deck(request: Ts<OptimizeRequest>) -> Result<Ts<OptimizationView>, JsError> {
    let req = request.to_rust()?;
    let db: ygo_core::CardDb = req.cards.into_iter().map(card::Card::from).collect();
    let deck: core_deck::Deck = req.deck.into();
    let papeis = ler_overrides(&req.overrides)?;

    // O pool precisa estar nos grupos, e nao so na lista de candidatas: uma
    // condicao conta `mao ∩ grupo`, entao carta sem grupo vale zero — que em
    // "minimize garnet" e a nota maxima. Sem isto o site trocaria um garnet
    // por outro e anunciaria que o numero de garnets caiu.
    let pool: Vec<u32> = if req.include_side {
        deck.side.clone()
    } else {
        Vec::new()
    };
    let (grupos, _) =
        analysis::groups_from_roles_with_pool(&deck, &db, &papeis, pool.iter().copied());

    let mut objetivo = optimizer::Objective::new();
    if req.maximize.is_empty() && req.minimize.is_empty() {
        objetivo = objetivo
            .with(optimizer::ObjectiveTerm::maximize(
                "abre com starter",
                condition::Condition::at_least("starter", 1),
            ))
            .with(optimizer::ObjectiveTerm::minimize(
                "compra garnet",
                condition::Condition::at_least("garnet", 1),
            ));
    } else {
        for t in &req.maximize {
            let c = dsl::parse(t).map_err(|e| JsError::new(&format!("maximizar {t:?}: {e}")))?;
            objetivo = objetivo.with(optimizer::ObjectiveTerm::maximize(t.clone(), c));
        }
        for t in &req.minimize {
            let c = dsl::parse(t).map_err(|e| JsError::new(&format!("minimizar {t:?}: {e}")))?;
            objetivo = objetivo.with(optimizer::ObjectiveTerm::minimize(t.clone(), c));
        }
    }

    let mut cfg = if req.fast {
        optimizer::OptimizerConfig::fast()
    } else {
        optimizer::OptimizerConfig::default()
    };
    if let Some(s) = req.steps {
        cfg = cfg.with_max_steps(s as usize);
    }
    cfg.allow_emptying_groups = req.allow_emptying;

    let opt = optimizer::Optimizer::new(&deck, &db, &grupos, &objetivo, cfg)
        .map_err(|e| JsError::new(&e.to_string()))?;
    let r = opt
        .hill_climb(&pool)
        .map_err(|e| JsError::new(&e.to_string()))?;

    let nome = |id: u32| {
        db.get(id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("<{id}>"))
    };

    Ok(OptimizationView {
        objective: objetivo
            .terms
            .iter()
            .map(|t| ObjectiveTermView {
                label: t.label.clone(),
                direction: if t.weight >= 0.0 {
                    "maximize".to_string()
                } else {
                    "minimize".to_string()
                },
            })
            .collect(),
        steps: r
            .steps
            .iter()
            .map(|s| SwapView {
                remove: s.swap.remove,
                remove_name: nome(s.swap.remove),
                add: s.swap.add,
                add_name: nome(s.swap.add),
                score_before: s.score_before,
                score_after: s.score_after,
                score_delta: s.score_delta,
                score_margin: s.score_margin,
                significant: s.significant(),
                iterations: s.iterations as u32,
                terms: s
                    .terms
                    .iter()
                    .map(|t| TermDeltaView {
                        label: t.label.clone(),
                        weight: t.weight,
                        before: t.before,
                        after: t.after,
                        delta: t.delta,
                        margin: t.margin,
                        significant: t.significant(),
                    })
                    .collect(),
                emptied_groups: s.emptied_groups.clone(),
            })
            .collect(),
        initial_score: r.initial_score,
        final_score: r.final_score,
        score_delta: r.score_delta(),
        stopped_because: stop_slug(r.stopped_because).to_string(),
        stop_label: stop_label(r.stopped_because).to_string(),
        blocked_by_emptying: !req.allow_emptying
            && r.stopped_because == optimizer::StopReason::NoImprovement,
        final_main: r.final_main.clone(),
    }
    .into_ts()?)
}

// --- validacao das correcoes de papel ---

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
#[serde(rename_all = "camelCase")]
pub struct OverrideCheck {
    pub ok: bool,
    /// Quantas correcoes o texto define.
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[tsify(optional)]
    pub error: Option<String>,
}

/// A logica de [`check_overrides`], testavel em alvo nativo.
fn checar_overrides(text: &str) -> OverrideCheck {
    match text.trim() {
        "" => OverrideCheck {
            ok: true,
            count: 0,
            error: None,
        },
        t => match overrides::parse(t) {
            Ok(o) => OverrideCheck {
                ok: true,
                count: o.len() as u32,
                error: None,
            },
            Err(e) => OverrideCheck {
                ok: false,
                count: 0,
                error: Some(e.to_string()),
            },
        },
    }
}

/// Confere o texto das correcoes de papel sem analisar deck nenhum.
///
/// Texto vazio e valido e significa "sem correcao": o campo comeca vazio, e
/// um campo vazio nao deve aparecer como erro.
#[wasm_bindgen(js_name = checkOverrides)]
pub fn check_overrides(text: &str) -> Result<Ts<OverrideCheck>, JsError> {
    Ok(checar_overrides(text).into_ts()?)
}

/// Os papeis que uma correcao pode atribuir.
///
/// Mesma lista de [`combo_groups`], mas exposta a parte porque o significado
/// e outro: ali sao grupos que uma condicao cita, aqui sao valores validos a
/// direita do `=`.
#[wasm_bindgen(js_name = overrideRoles)]
pub fn override_roles() -> Vec<String> {
    classify::Role::ALL
        .iter()
        .map(|r| r.label().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monstro(id: u32, desc: &str) -> card::Card {
        card::Card {
            id,
            name: format!("Carta {id}"),
            supertype: card::Supertype::Monster,
            frame: card::Frame::Effect,
            desc: desc.into(),
            archetype: None,
            attribute: Some(card::Attribute::Dark),
            race: Some("Dragon".into()),
            level: Some(4),
            atk: Some(1000),
            def: Some(1000),
            limit: None,
        }
    }

    /// 3 starters, 3 garnets e 34 fillers, igual ao cenario do nucleo.
    fn cenario() -> (Deck, Vec<Card>) {
        let mut cards = vec![
            monstro(1, "Add 1 monster from your Deck to your hand."),
            monstro(2, "A plain dragon."),
        ];
        cards.extend((100..134).map(|id| monstro(id, "A small beast.")));

        let mut main = vec![1, 1, 1, 2, 2, 2];
        main.extend(100..134);

        let deck = Deck {
            main,
            extra: vec![],
            side: vec![],
        };
        (deck, cards.into_iter().map(Card::from).collect())
    }

    #[test]
    fn card_faz_ida_e_volta_sem_perder_campo() {
        let original = monstro(14558127, "Add 1 monster from your Deck to your hand.");
        let espelho = Card::from(original.clone());
        let volta = card::Card::from(espelho);
        assert_eq!(original, volta);
    }

    #[test]
    fn todas_as_molduras_fazem_ida_e_volta() {
        for f in [
            card::Frame::Normal,
            card::Frame::Effect,
            card::Frame::Ritual,
            card::Frame::Fusion,
            card::Frame::Synchro,
            card::Frame::Xyz,
            card::Frame::Link,
            card::Frame::Pendulum,
            card::Frame::Spell,
            card::Frame::Trap,
            card::Frame::Token,
            card::Frame::Skill,
        ] {
            assert_eq!(card::Frame::from(Frame::from(f)), f);
        }
    }

    #[test]
    fn todos_os_atributos_fazem_ida_e_volta() {
        for a in [
            card::Attribute::Dark,
            card::Attribute::Light,
            card::Attribute::Earth,
            card::Attribute::Water,
            card::Attribute::Fire,
            card::Attribute::Wind,
            card::Attribute::Divine,
        ] {
            assert_eq!(card::Attribute::from(Attribute::from(a)), a);
        }
    }

    /// O contrato implicito entre `Role::label()` do nucleo e `from_label`
    /// daqui: se o nucleo renomear um papel, este teste cai antes do front.
    #[test]
    fn todo_rotulo_do_nucleo_volta_a_virar_role() {
        for r in [
            classify::Role::Starter,
            classify::Role::Extender,
            classify::Role::HandTrap,
            classify::Role::Boardbreaker,
            classify::Role::Consistency,
            classify::Role::Interaction,
            classify::Role::Garnet,
            classify::Role::Filler,
        ] {
            assert_eq!(Role::from_label(r.label()), Some(Role::from(r)));
        }
    }

    #[test]
    fn rotulo_desconhecido_vira_erro_e_nao_palpite() {
        assert!(Role::from_label("negador").is_none());
        assert!(role_or_err("negador").is_err());
    }

    #[test]
    fn parse_ydk_le_as_tres_zonas() {
        let deck = parse_ydk_impl("#main\n1\n1\n#extra\n2\n!side\n3\n").unwrap();
        assert_eq!(deck.main, vec![1, 1]);
        assert_eq!(deck.extra, vec![2]);
        assert_eq!(deck.side, vec![3]);
    }

    #[test]
    fn ydk_faz_ida_e_volta() {
        let (deck, _) = cenario();
        assert_eq!(parse_ydk_impl(&to_ydk_impl(deck.clone())).unwrap(), deck);
    }

    #[test]
    fn ydk_invalido_vira_erro_e_nao_panico() {
        assert!(parse_ydk_impl("#main\nnao-e-um-passcode\n").is_err());
    }

    #[test]
    fn analise_preenche_composicao_e_papeis() {
        let (deck, cards) = cenario();
        let a = analyze_impl(AnalyzeRequest {
            deck,
            cards,
            iterations: Some(10_000),
            overrides: None,
        })
        .unwrap();

        assert_eq!(a.composition.main_size, 40);
        assert_eq!(a.composition.monsters, 40);
        assert_eq!(a.composition.spells, 0);

        let starter = a
            .composition
            .by_role
            .iter()
            .find(|r| r.role == Role::Starter)
            .expect("faltou o papel starter");
        assert_eq!(starter.count, 3);
    }

    /// O mapa do nucleo vira vetor sem perder nem duplicar entrada.
    #[test]
    fn classificacoes_viram_vetor_de_um_registro_por_carta() {
        let (deck, cards) = cenario();
        let a = analyze_impl(AnalyzeRequest {
            deck,
            cards,
            iterations: Some(1_000),
            overrides: None,
        })
        .unwrap();

        let mut ids: Vec<u32> = a.classifications.iter().map(|c| c.card_id).collect();
        let antes = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), antes, "houve id repetido");
        assert_eq!(antes, 36, "36 cartas distintas no main");
    }

    #[test]
    fn carta_fora_da_base_sai_em_unknown_cards() {
        let (mut deck, cards) = cenario();
        deck.main.push(999_999);
        let a = analyze_impl(AnalyzeRequest {
            deck,
            cards,
            iterations: Some(1_000),
            overrides: None,
        })
        .unwrap();
        assert_eq!(a.unknown_cards, vec![999_999]);
    }

    #[test]
    fn opening_traz_todo_papel_simulado_e_jogar_por_segundo_ajuda() {
        let (deck, cards) = cenario();
        let a = analyze_impl(AnalyzeRequest {
            deck,
            cards,
            iterations: Some(100_000),
            overrides: None,
        })
        .unwrap();

        let starter = a
            .opening
            .iter()
            .find(|o| o.role == Role::Starter)
            .expect("faltou starter no opening");
        let exato = ygo_core::hypergeom::chance_of_opening(40, 3, 5).unwrap();

        assert_eq!(starter.copies, 3);
        assert!(
            (starter.going_first - exato).abs() < 0.01,
            "simulado {:.4} vs exato {:.4}",
            starter.going_first,
            exato
        );
        assert!(starter.going_second > starter.going_first);
    }

    #[test]
    fn iterations_omitido_usa_o_padrao_e_nao_zera_as_odds() {
        let (deck, cards) = cenario();
        let a = analyze_impl(AnalyzeRequest {
            deck,
            cards,
            iterations: None,
            overrides: None,
        })
        .unwrap();
        assert!(a.opening.iter().any(|o| o.going_first > 0.0));
    }

    #[test]
    fn sample_hand_devolve_o_tamanho_pedido_e_e_deterministico() {
        let (deck, _) = cenario();
        let pedido = SampleHandRequest {
            deck: deck.main.clone(),
            hand_size: 5,
            seed: 42,
        };
        let mao = sample_hand_impl(pedido.clone());
        assert_eq!(mao.len(), 5);
        assert_eq!(mao, sample_hand_impl(pedido));
    }

    #[test]
    fn sample_hand_nao_compra_mais_do_que_o_deck_tem() {
        let mao = sample_hand_impl(SampleHandRequest {
            deck: vec![1, 2, 3],
            hand_size: 10,
            seed: 7,
        });
        assert_eq!(mao.len(), 3);
    }

    #[test]
    fn hipergeometrica_bate_com_o_valor_conhecido() {
        let odds = hypergeometric_impl(40, 3, 5).unwrap();
        assert!((odds.at_least_one - 0.3375).abs() < 1e-3);
        assert_eq!(odds.exactly.len(), 4, "k de 0 a 3");
        assert_eq!(odds.at_least.len(), 4);
        assert!((odds.exactly.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert_eq!(odds.at_least[0], 1.0);
        assert!((odds.expected - 0.375).abs() < 1e-9);
    }

    #[test]
    fn comprar_mais_que_o_deck_vira_erro() {
        assert!(hypergeometric_impl(40, 3, 41).is_err());
    }

    /// Pedir mais copias do que o deck tem nao e erro, mas o resultado precisa
    /// dizer quantas foram realmente usadas.
    #[test]
    fn copias_acima_da_populacao_sao_reportadas_truncadas() {
        let odds = hypergeometric_impl(5, 99, 2).unwrap();
        assert_eq!(odds.successes, 5);
        assert_eq!(odds.at_least_one, 1.0);
    }

    #[test]
    fn versao_nao_e_vazia() {
        assert!(!version().is_empty());
    }
}

#[cfg(test)]
mod tests_grafo {
    use super::*;

    /// Os slugs atravessam a fronteira como texto solto e sao casados a mao no
    /// TypeScript (`COR_ARESTA`, `LABEL_ARESTA`). Divergir nao quebra nada:
    /// a aresta so perde a cor e vira cinza, calada. Este teste e o que
    /// transforma esse silencio em falha de build.
    #[test]
    fn slugs_de_aresta_sao_os_que_o_site_espera() {
        use graph::EdgeKind as K;
        assert_eq!(edge_kind_slug(K::Search), "search");
        assert_eq!(edge_kind_slug(K::SpecialSummon), "special_summon");
        assert_eq!(edge_kind_slug(K::SendToGy), "send_to_gy");
        assert_eq!(edge_kind_slug(K::Set), "set");
        assert_eq!(edge_kind_slug(K::Material), "material");
    }

    #[test]
    fn slugs_de_origem_sao_os_que_o_site_espera() {
        use graph::SourceZone as S;
        assert_eq!(source_slug(S::Deck), "deck");
        assert_eq!(source_slug(S::Hand), "hand");
        assert_eq!(source_slug(S::Graveyard), "graveyard");
        assert_eq!(source_slug(S::Extra), "extra");
        assert_eq!(source_slug(S::Material), "material");
    }

    /// `check_combo` devolve dentro do `ComboCheck`, nao como erro de JS: o
    /// site precisa distinguir "voce digitou errado" de "o WASM quebrou".
    #[test]
    fn combo_invalido_nao_vira_excecao() {
        for (entrada, trecho) in [
            ("", "escreva uma condicao"),
            ("starter >=", "esperava um numero"),
            ("naoexiste >= 1", "naoexiste"),
        ] {
            let c = checar_combo(entrada);
            assert!(!c.ok, "{entrada:?} deveria ser invalida");
            let msg = c.error.unwrap_or_default();
            assert!(
                msg.contains(trecho),
                "{entrada:?} deveria explicar {trecho:?}, veio {msg:?}"
            );
        }
    }

    #[test]
    fn combo_valido_volta_normalizado() {
        let c = checar_combo("  starter>=1   and   garnet <= 2 ");
        assert!(c.ok, "deveria ser valida: {:?}", c.error);
        assert_eq!(
            c.normalized.as_deref(),
            Some("starter >= 1 AND garnet <= 2")
        );
    }

    #[test]
    fn grupos_do_combo_acompanham_o_nucleo() {
        let g = combo_groups();
        assert_eq!(g.len(), ygo_core::classify::Role::ALL.len());
        assert!(g.contains(&"starter".to_string()));
        assert!(g.contains(&"handtrap".to_string()));
    }

    #[test]
    fn texto_vazio_de_correcoes_e_valido() {
        // O campo comeca vazio; marcar isso como erro seria ruido constante.
        let c = checar_overrides("   \n  ");
        assert!(c.ok);
        assert_eq!(c.count, 0);
        assert!(c.error.is_none());
    }

    #[test]
    fn correcao_invalida_nao_vira_excecao() {
        let c = checar_overrides("8240199 = chefe");
        assert!(!c.ok);
        let msg = c.error.unwrap_or_default();
        assert!(msg.contains("linha 1"), "deveria apontar a linha: {msg:?}");
        assert!(
            msg.contains("starter"),
            "deveria listar os validos: {msg:?}"
        );
    }

    #[test]
    fn correcao_valida_conta_as_entradas() {
        let c = checar_overrides("# nota\n8240199 = starter\nPot of Prosperity = garnet\n");
        assert!(c.ok, "{:?}", c.error);
        assert_eq!(c.count, 2);
    }

    #[test]
    fn slugs_de_parada_sao_os_que_o_site_espera() {
        use optimizer::StopReason as S;
        assert_eq!(stop_slug(S::NoImprovement), "no_improvement");
        assert_eq!(stop_slug(S::WithinNoise), "within_noise");
        assert_eq!(stop_slug(S::StepLimit), "step_limit");
        assert_eq!(stop_slug(S::NoCandidates), "no_candidates");
        // O rotulo e o que a pessoa le; so precisa nao estar vazio.
        for r in [
            S::NoImprovement,
            S::WithinNoise,
            S::StepLimit,
            S::NoCandidates,
        ] {
            assert!(!stop_label(r).is_empty());
        }
    }

    #[test]
    fn slugs_de_handtrap_sao_os_que_o_site_espera() {
        use vulnerability::HandTrap as H;
        assert_eq!(handtrap_slug(H::Ash), "ash");
        assert_eq!(handtrap_slug(H::Droll), "droll");
        assert_eq!(handtrap_slug(H::Nibiru), "nibiru");
        assert_eq!(handtrap_slug(H::Imperm), "imperm");
    }

    #[test]
    fn slugs_de_impacto_sao_os_que_o_site_espera() {
        use vulnerability::ImpactKind as I;
        assert_eq!(impact_slug(I::Breaks), "breaks");
        assert_eq!(impact_slug(I::Exposes), "exposes");
    }

    #[test]
    fn slugs_de_zona_sao_os_que_o_site_espera() {
        use core_deck::Zone;
        assert_eq!(zone_slug(Zone::Main), "main");
        assert_eq!(zone_slug(Zone::Extra), "extra");
        assert_eq!(zone_slug(Zone::Side), "side");
    }
}

#[cfg(test)]
mod testes_sinergia_bridge {
    use super::*;

    fn tabela(version: u32) -> SynergyTableInput {
        SynergyTableInput {
            version,
            corpus_size: 120,
            corpus_label: Some("meus decks".into()),
            cards_considered: 50,
            pairs_tested: 1225,
            max_q: 0.05,
            min_lift: 1.5,
            pairs: vec![MeasuredLinkFile {
                a: 1,
                b: 2,
                lift: 3.0,
                q_value: 0.001,
                decks_both: 40,
            }],
        }
    }

    /// O contrato que faltava: o que o core grava tem de ser lido aqui.
    ///
    /// Sem este teste, renomear um campo de um lado so compila nos dois
    /// crates e quebra apenas no navegador, com "missing field qValue" —
    /// que foi exatamente o que aconteceu.
    #[test]
    fn tabela_do_core_e_lida_aqui() {
        use ygo_core::cooccurrence::{MeasuredLink, SynergyTable, TABLE_VERSION};
        let original = SynergyTable {
            version: TABLE_VERSION,
            corpus_size: 60,
            corpus_label: Some("corpus de teste".into()),
            cards_considered: 46,
            pairs_tested: 1035,
            max_q: 0.05,
            min_lift: 1.5,
            pairs: vec![MeasuredLink {
                a: 10045474,
                b: 14558127,
                lift: 2.0,
                q_value: 1.5e-16,
                decks_both: 30,
            }],
        };
        let json = serde_json::to_string(&original).expect("core deveria serializar");

        let lido: SynergyTableInput = serde_json::from_str(&json)
            .unwrap_or_else(|e| panic!("a ponte nao le o que o core grava: {e}\nJSON: {json}"));

        // E os valores tem de sobreviver a ida e volta, nao so os nomes.
        let convertido = ler_sinergia(&Some(lido))
            .expect("versao corrente deveria passar")
            .expect("deveria vir tabela");
        assert_eq!(convertido, original, "a tabela mudou no caminho");
    }

    #[test]
    fn sem_tabela_nao_e_erro() {
        assert!(ler_sinergia(&None).expect("nao deveria falhar").is_none());
    }

    #[test]
    fn versao_conhecida_passa_e_preserva_os_numeros() {
        let t = ler_sinergia(&Some(tabela(cooccurrence::TABLE_VERSION)))
            .expect("deveria aceitar")
            .expect("deveria vir tabela");
        assert_eq!(t.corpus_size, 120);
        assert_eq!(t.corpus_label.as_deref(), Some("meus decks"));
        assert_eq!(t.pairs.len(), 1);
        assert_eq!(t.pairs[0].decks_both, 40);
    }

    /// Versao desconhecida e recusada com motivo, nao lida pela metade.
    #[test]
    fn versao_futura_e_recusada_dizendo_o_que_fazer() {
        let e = ler_sinergia(&Some(tabela(cooccurrence::TABLE_VERSION + 1)))
            .expect_err("deveria recusar");
        assert!(e.contains("versao"), "{e}");
        assert!(
            e.contains("--exportar"),
            "a mensagem tem de dizer como resolver: {e}"
        );
    }
}
