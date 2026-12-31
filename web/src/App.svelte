<script lang="ts">
  import Grafo from './lib/Grafo.svelte'
  import Vulnerabilidade from './lib/Vulnerabilidade.svelte'
  import Otimizador from './lib/Otimizador.svelte'
  import Papeis from './lib/Papeis.svelte'
  import DeckVisual from './lib/DeckVisual.svelte'
  import { analyzer } from './lib/analyzer'
  import { fetchCards, fetchCardsByName } from './lib/api'
  import { carregarSinergia } from './lib/sinergia'
  import { ROLE_COLOR, ROLE_LABEL, pct } from './lib/roles'
  import type { SynergyTableInput } from '../pkg/ygo_wasm'
  import type {
    Card,
    DeckAnalysis,
    Deck,
    DeckGraphView,
    VulnerabilityView,
    OptimizationView,
    ImportNote,
  } from '../pkg/ygo_wasm'

  let entrada = $state('')
  let iteracoes = $state(100_000)
  let analise = $state<DeckAnalysis | null>(null)
  /** O grafo e montado junto da analise, do mesmo deck ja resolvido. */
  let grafo = $state<DeckGraphView | null>(null)
  /**
   * A vulnerabilidade vem depois, e nao junto: ela roda uma simulacao por
   * carta candidata a ponto de falha, entao custa uma ordem de grandeza mais
   * que a analise. Mostrar o resto da pagina antes dela evita prender a tela.
   */
  let vuln = $state<VulnerabilityView | null>(null)
  let calculandoVuln = $state(false)
  /**
   * As cartas resolvidas, guardadas para recalcular a vulnerabilidade com
   * outro combo sem reimportar nem bater na API de novo.
   */
  /**
   * Precisa ser `$state` porque vai para um componente no template: sem isto
   * trocar de deck nao redesenharia as cartas. Em compensacao vira Proxy, e
   * Proxy nao sobrevive ao structured clone — toda ida ao worker passa por
   * `$state.snapshot`, igual ao `deck`.
   */
  let cartasResolvidas = $state<Card[]>([])
  /**
   * Correcoes manuais de papel, aplicadas a tudo que depende de papel.
   * String vazia significa "so a heuristica".
   */
  let papeis = $state('')

  /** O otimizador so roda quando pedido: e a conta mais cara daqui. */
  let otimizacao = $state<OptimizationView | null>(null)
  let otimizando = $state(false)
  let mao = $state<{ id: number; nome: string }[]>([])
  let carregando = $state(false)
  let erro = $state<string | null>(null)
  /**
   * Problema com a tabela de sinergia. Fica separado de `erro` porque nao
   * impede nada: o deck e analisado igual, so falta uma camada do grafo.
   * Tratar como erro de verdade esconderia a analise por causa de um extra.
   */
  let avisoSinergia = $state<string | null>(null)
  let duracao = $state(0)

  /** O deck ja resolvido, para nao reinterpretar o texto a cada mao sorteada. */
  let deck = $state<Deck | null>(null)
  /** De qual formato veio, e o que a importacao decidiu sozinha. */
  let origem = $state<string | null>(null)
  let notas = $state<ImportNote[]>([])

  /** Nome por passcode, para traduzir a mao e as classificacoes. */
  let nomes = $state(new Map<number, string>())

  // A leitura so e util quando ha starter; derivar evita recalcular na marra.
  const starter = $derived(analise?.opening.find((o) => o.role === 'starter') ?? null)
  const garnet = $derived(analise?.opening.find((o) => o.role === 'garnet') ?? null)

  /** Classificacoes que o usuario deveria conferir: a heuristica erra. */
  const duvidosas = $derived(
    (analise?.classifications ?? []).filter((c) => c.confidence < 0.6).slice(0, 10),
  )

  /**
   * Observacoes que mudam o resultado merecem destaque; as demais sao
   * informativas. Carta que nao existe e zona que nao deu para separar
   * alteram a analise, entao nao podem passar como rodape discreto.
   */
  const notasGraves = $derived(
    notas.filter((n) =>
      ['name_not_found', 'id_not_found', 'side_indistinguishable'].includes(n.kind),
    ),
  )
  const notasLeves = $derived(notas.filter((n) => !notasGraves.includes(n)))

  /**
   * Interpreta o texto colado e busca as cartas.
   *
   * Sao duas buscas porque os formatos citam as cartas de formas diferentes:
   * o .ydk e o JSON do Tabletop trazem passcodes, a lista textual traz nomes.
   */
  async function importar(texto: string): Promise<Card[]> {
    const info = await analyzer.inspect(texto)
    origem = info.label

    const porId = info.ids.length ? await fetchCards(info.ids) : { cards: [] }
    const porNome = info.names.length
      ? await fetchCardsByName(info.names)
      : { cards: [] }

    const cards = [...porId.cards, ...porNome.cards]
    const resultado = await analyzer.import(texto, cards)

    deck = resultado.deck
    notas = resultado.notes
    return cards
  }

  /**
   * Roda so a vulnerabilidade, reaproveitando o deck e as cartas ja
   * resolvidos. Trocar o combo nao precisa reimportar nem rebaixar a API.
   */
  async function medirVulnerabilidade(combo?: string) {
    if (!deck) return
    calculandoVuln = true
    erro = null
    try {
      vuln = await analyzer.vulnerability(
        $state.snapshot(deck),
        $state.snapshot(cartasResolvidas),
        iteracoes,
        combo,
        papeis,
      )
    } catch (e) {
      erro = e instanceof Error ? e.message : String(e)
    } finally {
      calculandoVuln = false
    }
  }

  async function otimizar(incluirSide: boolean, permitirEsvaziar: boolean) {
    if (!deck) return
    otimizando = true
    erro = null
    try {
      otimizacao = await analyzer.optimize(
        $state.snapshot(deck),
        $state.snapshot(cartasResolvidas),
        incluirSide,
        permitirEsvaziar,
        papeis,
      )
    } catch (e) {
      erro = e instanceof Error ? e.message : String(e)
    } finally {
      otimizando = false
    }
  }

  /**
   * Troca as correcoes e refaz a analise inteira.
   *
   * Nao da para recalcular so uma secao aqui, diferente do combo: o papel
   * entra na composicao, nos grupos, no grafo e no otimizador.
   */
  async function aplicarPapeis(texto: string) {
    papeis = texto
    if (deck) await analisar()
  }

  async function analisar() {
    if (!entrada.trim()) return
    carregando = true
    erro = null
    analise = null
    grafo = null
    vuln = null
    otimizacao = null
    const inicio = performance.now()

    try {
      const cards = await importar(entrada)
      cartasResolvidas = cards
      nomes = new Map(cards.map((c) => [c.id, c.name]))

      if (!deck) throw new Error('nao consegui montar o deck')
      // `$state.snapshot` e obrigatorio aqui: `deck` e um Proxy reativo do
      // Svelte 5, e Proxy nao sobrevive ao structured clone do postMessage.
      // Sem isto o worker recusa a mensagem com "could not be cloned".
      // Uma copia so do snapshot serve para as duas chamadas.
      const instantaneo = $state.snapshot(deck)
      analise = await analyzer.analyze(instantaneo, cards, iteracoes, papeis)
      grafo = await analyzer.graph(instantaneo, cards, papeis, await tabelaSinergia())
      duracao = Math.round(performance.now() - inicio)
      await sortearMao()

      // Fora do cronometro e depois da primeira pintura, de proposito.
      await medirVulnerabilidade()
    } catch (e) {
      erro = e instanceof Error ? e.message : String(e)
      analise = null
    } finally {
      carregando = false
    }
  }

  /**
   * A tabela de sinergia, ou nada. Falha aqui vira aviso, nunca erro: sem
   * tabela o site e o que sempre foi.
   */
  async function tabelaSinergia(): Promise<SynergyTableInput | undefined> {
    try {
      const t = await carregarSinergia()
      avisoSinergia = null
      return t ?? undefined
    } catch (e) {
      avisoSinergia = e instanceof Error ? e.message : String(e)
      return undefined
    }
  }

  async function sortearMao() {
    if (!deck) return
    const main = $state.snapshot(deck).main
    const ids = await analyzer.hand(main, 5, Math.floor(Math.random() * 2 ** 32))
    mao = ids.map((id) => ({ id, nome: nomes.get(id) ?? `<${id}>` }))
  }

  async function carregarExemplo() {
    const r = await fetch('./blue-eyes.ydk')
    entrada = await r.text()
    await analisar()
  }

  function aoSoltar(e: DragEvent) {
    e.preventDefault()
    const arquivo = e.dataTransfer?.files[0]
    if (!arquivo) return
    arquivo.text().then((t) => {
      entrada = t
    })
  }
</script>

<main class="mx-auto max-w-5xl px-6 py-10">
  <header class="mb-8">
    <h1 class="text-3xl font-bold tracking-tight">Analisador de Deck</h1>
    <p class="mt-1 text-[var(--color-apagado)]">
      Composição, consistência e probabilidade de abertura. Tudo roda no seu navegador.
    </p>
  </header>

  <section
    class="rounded-lg border border-[var(--color-borda)] bg-[var(--color-painel)] p-4"
    ondragover={(e) => e.preventDefault()}
    ondrop={aoSoltar}
    aria-label="Entrada do deck"
  >
    <textarea
      bind:value={entrada}
      rows="7"
      placeholder="Cole um .ydk, o JSON do Tabletop Simulator ou a lista de cartas do YGOPRODeck — ou arraste o arquivo para esta área"
      class="w-full resize-y rounded border border-[var(--color-borda)] bg-[var(--color-fundo)] p-3 font-mono text-sm outline-none focus:border-[var(--color-extender)]"
    ></textarea>

    <div class="mt-3 flex flex-wrap items-center gap-3">
      <button
        onclick={analisar}
        disabled={carregando || !entrada.trim()}
        class="rounded bg-[var(--color-starter)] px-4 py-2 font-medium text-black disabled:opacity-40"
      >
        {carregando ? 'Analisando…' : 'Analisar'}
      </button>

      <button
        onclick={carregarExemplo}
        class="rounded border border-[var(--color-borda)] px-4 py-2 hover:border-[var(--color-extender)]"
      >
        Usar deck de exemplo
      </button>

      <label class="ml-auto flex items-center gap-2 text-sm text-[var(--color-apagado)]">
        Iterações
        <select
          bind:value={iteracoes}
          class="rounded border border-[var(--color-borda)] bg-[var(--color-fundo)] px-2 py-1"
        >
          <option value={10_000}>10 mil</option>
          <option value={100_000}>100 mil</option>
          <option value={1_000_000}>1 milhão</option>
        </select>
      </label>
    </div>

    <div class="mt-3">
      <Papeis valor={papeis} aplicando={carregando} onAplicar={aplicarPapeis} />
    </div>

    {#if erro}
      <p class="mt-3 rounded border border-[var(--color-garnet)] p-2 text-sm text-[var(--color-garnet)]">
        {erro}
      </p>
    {/if}

    {#if origem && notas.length > 0}
      <div class="mt-3 space-y-2 text-sm">
        <!--
          Graves primeiro: carta que nao resolveu e zona que nao deu para
          separar mudam os numeros da analise. Esconder isso num rodape faria
          o site mentir com cara de precisao.
        -->
        {#if notasGraves.length > 0}
          <div class="rounded border border-[var(--color-garnet)] p-3">
            <p class="mb-1 font-medium text-[var(--color-garnet)]">
              Lido como {origem} — confira antes de tirar conclusões
            </p>
            <ul class="list-disc space-y-1 pl-5 text-[var(--color-apagado)]">
              {#each notasGraves as n (n.kind + n.message)}
                <li>{n.message}</li>
              {/each}
            </ul>
          </div>
        {/if}

        {#if notasLeves.length > 0}
          <div class="rounded border border-[var(--color-borda)] p-3">
            <!-- Sem repetir o cabecalho quando a caixa grave ja o deu. -->
            <p class="mb-1 font-medium">
              {notasGraves.length > 0 ? 'Também:' : `Lido como ${origem}`}
            </p>
            <ul class="list-disc space-y-1 pl-5 text-[var(--color-apagado)]">
              {#each notasLeves as n (n.kind + n.message)}
                <li>{n.message}</li>
              {/each}
            </ul>
          </div>
        {/if}
      </div>
    {:else if origem && analise}
      <p class="mt-3 text-sm text-[var(--color-apagado)]">Lido como {origem}.</p>
    {/if}
  </section>

  <!--
    As cartas vem logo depois da entrada, antes dos numeros: e a confirmacao
    visual de que a lista foi lida do jeito certo. Um passcode que nao
    resolveu aparece aqui como lacuna, nao como um numero a menos la embaixo.
  -->
  {#if avisoSinergia}
    <p
      class="mt-4 rounded-lg border border-[var(--color-interaction)] bg-[var(--color-painel)] p-3 text-sm text-[var(--color-interaction)]"
    >
      A tabela de sinergia foi ignorada: {avisoSinergia}. O resto da análise não depende dela.
    </p>
  {/if}

  {#if deck && analise}
    <div class="mt-6">
      <DeckVisual {deck} cards={cartasResolvidas} />
    </div>
  {/if}

  {#if analise}
    <section class="mt-6 grid gap-4 sm:grid-cols-3">
      <div class="rounded-lg border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
        <h2 class="mb-2 text-sm font-semibold text-[var(--color-apagado)]">Composição</h2>
        <p class="tabular text-2xl font-bold">{analise.composition.mainSize}</p>
        <p class="text-sm text-[var(--color-apagado)]">
          {analise.composition.monsters} monstros · {analise.composition.spells} mágicas · {analise.composition.traps} armadilhas
        </p>
      </div>

      {#if starter}
        <div class="rounded-lg border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
          <h2 class="mb-2 text-sm font-semibold text-[var(--color-apagado)]">Abre com starter</h2>
          <p class="tabular text-2xl font-bold" style:color={ROLE_COLOR.starter}>
            {pct(starter.goingFirst)}
          </p>
          <p class="text-sm text-[var(--color-apagado)]">
            {starter.copies} cópias · {pct(starter.goingSecond)} jogando por segundo
          </p>
        </div>
      {/if}

      {#if garnet}
        <div class="rounded-lg border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
          <h2 class="mb-2 text-sm font-semibold text-[var(--color-apagado)]">Abre com garnet</h2>
          <p class="tabular text-2xl font-bold" style:color={ROLE_COLOR.garnet}>
            {pct(garnet.goingFirst)}
          </p>
          <p class="text-sm text-[var(--color-apagado)]">{garnet.copies} cartas mortas</p>
        </div>
      {/if}
    </section>

    <section class="mt-4 rounded-lg border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
      <h2 class="mb-3 font-semibold">Chance de abrir, por papel</h2>
      <table class="w-full text-sm">
        <thead class="text-left text-[var(--color-apagado)]">
          <tr>
            <th class="pb-2 font-medium">Papel</th>
            <th class="pb-2 font-medium">Cópias</th>
            <th class="pb-2 font-medium">Jogando 1º</th>
            <th class="pb-2 font-medium">Jogando 2º</th>
          </tr>
        </thead>
        <tbody>
          {#each analise.opening as o (o.role)}
            <tr class="border-t border-[var(--color-borda)]">
              <td class="py-2">
                <span
                  class="mr-2 inline-block h-2 w-2 rounded-full align-middle"
                  style:background={ROLE_COLOR[o.role]}
                ></span>
                {ROLE_LABEL[o.role]}
              </td>
              <td class="tabular py-2">{o.copies}</td>
              <td class="py-2">
                <div class="flex items-center gap-2">
                  <div class="h-1.5 w-28 rounded bg-[var(--color-fundo)]">
                    <div
                      class="h-full rounded"
                      style:width="{o.goingFirst * 100}%"
                      style:background={ROLE_COLOR[o.role]}
                    ></div>
                  </div>
                  <span class="tabular">{pct(o.goingFirst)}</span>
                </div>
              </td>
              <td class="tabular py-2 text-[var(--color-apagado)]">{pct(o.goingSecond)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p class="mt-3 text-xs text-[var(--color-apagado)]">
        {iteracoes.toLocaleString('pt-BR')} mãos simuladas em {duracao} ms, no seu navegador.
      </p>
    </section>

    {#if vuln}
      <div class="mt-4">
        <Vulnerabilidade
          {vuln}
          calculando={calculandoVuln}
          onAplicar={(combo) => medirVulnerabilidade(combo)}
        />
      </div>
    {:else if calculandoVuln}
      <p class="mt-4 text-sm text-[var(--color-apagado)]">Medindo vulnerabilidade…</p>
    {/if}

    {#if analise && deck}
      <div class="mt-4">
        <Otimizador
          resultado={otimizacao}
          calculando={otimizando}
          temSide={deck.side.length > 0}
          onRodar={otimizar}
        />
      </div>
    {/if}

    {#if grafo && grafo.nodes.length > 0}
      <div class="mt-4">
        <Grafo {grafo} />
      </div>
    {/if}

    <section class="mt-4 rounded-lg border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
      <div class="mb-3 flex items-center justify-between">
        <h2 class="font-semibold">Mão inicial</h2>
        <button
          onclick={sortearMao}
          class="rounded border border-[var(--color-borda)] px-3 py-1 text-sm hover:border-[var(--color-extender)]"
        >
          Sortear outra
        </button>
      </div>
      <ul class="flex flex-wrap gap-2">
        {#each mao as carta, i (i)}
          <li class="rounded border border-[var(--color-borda)] bg-[var(--color-fundo)] px-3 py-2 text-sm">
            {carta.nome}
          </li>
        {/each}
      </ul>
    </section>

    {#if analise.unknownCards.length > 0}
      <section class="mt-4 rounded-lg border border-[var(--color-boardbreaker)] p-4 text-sm">
        <strong>{analise.unknownCards.length} carta(s) não encontrada(s).</strong>
        A análise seguiu sem elas: {analise.unknownCards.slice(0, 8).join(', ')}
      </section>
    {/if}

    {#if duvidosas.length > 0}
      <section class="mt-4 rounded-lg border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
        <h2 class="font-semibold">Classificações de baixa confiança</h2>
        <p class="mb-3 text-sm text-[var(--color-apagado)]">
          A classificação é heurística e erra. Confira estas antes de confiar nos números.
        </p>
        <ul class="space-y-1 text-sm">
          {#each duvidosas as c (c.cardId)}
            <li class="flex justify-between gap-4 border-t border-[var(--color-borda)] py-1">
              <span>{nomes.get(c.cardId) ?? c.cardId}</span>
              <span style:color={ROLE_COLOR[c.role]}>{ROLE_LABEL[c.role]}</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  {/if}
</main>
