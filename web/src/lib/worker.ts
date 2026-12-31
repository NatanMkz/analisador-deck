/**
 * O Web Worker que roda a analise.
 *
 * Existe por um motivo medido, nao por principio: `analyzeDeck` com 100 mil
 * iteracoes leva cerca de 78 ms em release. Na thread principal isso seriam
 * quatro quadros perdidos a cada analise, e o custo cresce linearmente com as
 * iteracoes. Aqui, a interface continua fluida.
 *
 * O worker NAO faz rede: quem busca as cartas e a thread principal, e as passa
 * prontas. Isso mantem o WASM livre de I/O, como o nucleo Rust.
 */

import * as Comlink from 'comlink'
import init, {
  analyzeDeck,
  analyzeVulnerability,
  checkCombo,
  comboGroups,
  checkOverrides,
  overrideRoles,
  optimizeDeck,
  buildGraph,
  hypergeometric,
  importDeck,
  inspectImport,
  parseYdk,
  sampleHand,
  version,
} from '../../pkg/ygo_wasm'
import type {
  AnalyzeRequest,
  Card,
  Deck,
  DeckAnalysis,
  DeckGraphView,
  SynergyTableInput,
  DrawOdds,
  VulnerabilityView,
  ComboCheck,
  OverrideCheck,
  OptimizationView,
  ImportInfo,
  ImportOutcome,
} from '../../pkg/ygo_wasm'

let pronto: Promise<unknown> | null = null

/** Inicializa o WASM uma unica vez, mesmo sob chamadas concorrentes. */
function garantirInit(): Promise<unknown> {
  pronto ??= init()
  return pronto
}

const api = {
  async version(): Promise<string> {
    await garantirInit()
    return version()
  },

  async parse(ydk: string): Promise<Deck> {
    await garantirInit()
    return parseYdk(ydk)
  },


  /**
   * Interpreta uma decklist em qualquer formato e diz o que buscar.
   *
   * Aceita .ydk, o JSON do Tabletop Simulator e a lista textual do
   * YGOPRODeck; o formato e detectado pelo conteudo.
   */
  async inspect(text: string): Promise<ImportInfo> {
    await garantirInit()
    return inspectImport(text)
  },

  /** Resolve a decklist contra as cartas ja buscadas. */
  async import(text: string, cards: Card[]): Promise<ImportOutcome> {
    await garantirInit()
    return importDeck({ text, cards })
  },
  async analyze(
    deck: Deck,
    cards: Card[],
    iterations: number,
    overrides?: string,
  ): Promise<DeckAnalysis> {
    await garantirInit()
    const req: AnalyzeRequest = { deck, cards, iterations, overrides }
    return analyzeDeck(req)
  },

  /**
   * Confere uma condicao da DSL sem simular nada.
   *
   * E barato de proposito: da para chamar a cada tecla digitada, enquanto
   * `vulnerability` custa centenas de milhares de maos.
   */
  async checkCombo(texto: string): Promise<ComboCheck> {
    await garantirInit()
    return checkCombo(texto)
  },

  /** Confere o texto das correcoes de papel, sem analisar deck nenhum. */
  async checkOverrides(texto: string): Promise<OverrideCheck> {
    await garantirInit()
    return checkOverrides(texto)
  },

  /** Os papeis que uma correcao pode atribuir. */
  async overrideRoles(): Promise<string[]> {
    await garantirInit()
    return overrideRoles()
  },

  /** Os nomes de grupo que uma condicao pode citar. */
  async comboGroups(): Promise<string[]> {
    await garantirInit()
    return comboGroups()
  },

  /**
   * Mede de que o deck morre: dependencia de carta unica, handtraps do
   * oponente e disputa pela Normal Summon.
   *
   * `combo` e a condicao que define "mao jogavel", na DSL; omitida, usa
   * `starter >= 1`, a mesma pergunta do resto da ferramenta.
   */
  async vulnerability(
    deck: Deck,
    cards: Card[],
    iterations: number,
    combo?: string,
    overrides?: string,
  ): Promise<VulnerabilityView> {
    await garantirInit()
    return analyzeVulnerability({ deck, cards, iterations, combo, overrides })
  },

  /**
   * Procura trocas de uma copia que melhorem a consistencia.
   *
   * A operacao mais cara daqui: avalia centenas de variantes por passo. Usa
   * o perfil `fast` porque o build de WASM roda sem rayon, num unico nucleo.
   */
  async optimize(
    deck: Deck,
    cards: Card[],
    includeSide: boolean,
    allowEmptying: boolean,
    overrides?: string,
  ): Promise<OptimizationView> {
    await garantirInit()
    return optimizeDeck({
      deck,
      cards,
      maximize: [],
      minimize: [],
      includeSide,
      allowEmptying,
      fast: true,
      overrides,
    })
  },

  /** Monta o grafo de dependencias: quem busca, invoca ou serve de material. */
  async graph(
    deck: Deck,
    cards: Card[],
    overrides?: string,
    synergy?: SynergyTableInput,
  ): Promise<DeckGraphView> {
    await garantirInit()
    return buildGraph({ deck, cards, overrides, synergy })
  },
  // Recebe os passcodes do main, nao o Deck inteiro: sortear mao so olha o main.
  async hand(main: number[], size: number, seed: number): Promise<number[]> {
    await garantirInit()
    // `sampleHand` devolve Uint32Array, que nao atravessa o Comlink tao bem
    // quanto um array comum; a mao tem 5 ou 6 itens, a conversao e irrelevante.
    return Array.from(sampleHand({ deck: main, handSize: size, seed }))
  },

  async odds(population: number, copies: number, draws: number): Promise<DrawOdds> {
    await garantirInit()
    return hypergeometric(population, copies, draws)
  },
}

export type AnalyzerApi = typeof api

Comlink.expose(api)
