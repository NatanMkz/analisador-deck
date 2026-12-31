<script lang="ts">
  /**
   * O grafo de dependencias do deck: quem busca, invoca ou serve de material
   * para quem.
   *
   * O filtro de confianca nao e enfeite. Um deck real de 39 cartas distintas
   * gera 158 arestas, e desenhar tudo produz um novelo que nao responde
   * pergunta nenhuma. A inferencia e textual e pontua de 0.4 (alvo generico,
   * tipo "adicione 1 monstro do deck a sua mao") a 0.8 (nome proprio no
   * texto), e so 61 daquelas 158 passam de 0.6. O corte e o que separa
   * desenho de borrao, entao vem ligado.
   */
  import type { Core, CytoscapeOptions, ElementDefinition } from 'cytoscape'
  import { ROLE_COLOR, ROLE_LABEL } from './roles'
  import type { DeckGraphView, GraphEdge, Role } from '../../pkg/ygo_wasm'

  let { grafo }: { grafo: DeckGraphView } = $props()

  let container: HTMLDivElement
  let cy: Core | null = null

  /**
   * O Cytoscape entra por import dinamico, nao estatico.
   *
   * Ele sozinho leva o bundle de 62 kB para 514 kB, e o grafo so existe depois
   * que o usuario analisa um deck: cobrar isso de quem abriu a pagina e nunca
   * colou nada seria desperdicio. O Vite separa num chunk proprio.
   */
  let cytoscape: ((opcoes: CytoscapeOptions) => Core) | null = null

  /**
   * Identifica a montagem corrente. Como `montar` virou assincrona, duas
   * podem estar em voo ao mesmo tempo (mexer no filtro durante o download);
   * sem o selo, a que chegasse depois sobrescreveria a mais recente.
   */
  let geracao = 0

  let confianca = $state(0.6)
  let mostrarExtra = $state(true)
  let selecionado = $state<number | null>(null)

  /** Cor da aresta por tipo de acesso. */
  const COR_ARESTA: Record<string, string> = {
    search: '#58a6ff',
    special_summon: '#3fb950',
    send_to_gy: '#bc8cff',
    set: '#e3b341',
    material: '#6e7681',
  }

  /** Cor so dos pares medidos: nao e papel nem tipo de acesso, e outra coisa. */
  const COR_MEDIDA = '#2dd4bf'

  /**
   * Parametros do layout, num lugar so para o botao Reorganizar nao divergir
   * do desenho inicial.
   *
   * A repulsao alta e o comprimento de aresta generoso existem para dar espaco
   * ao rotulo: sem isso os nomes colidem mesmo com elipse.
   */
  const LAYOUT = {
    name: 'cose',
    // Espalhar demais tem um custo escondido: com `fit` ligado, quanto maior
    // a area ocupada menor o zoom final, e o rotulo encolhe junto. Estes
    // valores sao o meio-termo em que o grafo cabe no quadro com o nome ainda
    // legivel.
    nodeRepulsion: 6500,
    idealEdgeLength: 70,
    componentSpacing: 90,
    nodeOverlap: 16,
    fit: true,
    padding: 24,
  } as const

  const LABEL_ARESTA: Record<string, string> = {
    search: 'busca',
    special_summon: 'invoca',
    send_to_gy: 'manda ao cemitério',
    set: 'coloca virada',
    material: 'serve de material',
  }

  /**
   * Os pares medidos comecam ligados quando ha tabela: esconder por padrao o
   * que foi medido, mantendo o que foi inferido do texto, inverteria a
   * confianca que cada camada merece.
   */
  let mostrarMedidos = $state(true)

  const nos = $derived(grafo.nodes.filter((n) => mostrarExtra || n.zone !== 'extra'))

  const visiveis = $derived(new Set(nos.map((n) => n.id)))

  /**
   * Uma aresta so entra se os dois extremos estiverem visiveis: o Cytoscape
   * lanca excecao ao receber aresta apontando para no inexistente.
   */
  const arestas = $derived(
    grafo.edges.filter(
      (e) => e.confidence >= confianca && visiveis.has(e.from) && visiveis.has(e.to),
    ),
  )

  const corpus = $derived(grafo.corpus ?? null)

  /**
   * Pares da tabela que existem neste deck, independente do interruptor: e
   * isto que a linha de procedencia descreve. Ela fala da tabela, nao do
   * filtro, senao desligar a camada faria a tela dizer "0 pares medidos em
   * 60 decks", que soa como tabela vazia.
   */
  const medidosNoDeck = $derived(
    grafo.measured.filter((m) => visiveis.has(m.a) && visiveis.has(m.b)),
  )

  /** O que vai para a tela. Mesma regra das arestas, mais o interruptor. */
  const medidos = $derived(mostrarMedidos ? medidosNoDeck : [])

  const porId = $derived(new Map(grafo.nodes.map((n) => [n.id, n])))

  const noSelecionado = $derived(selecionado === null ? null : (porId.get(selecionado) ?? null))
  const saindo = $derived(arestas.filter((e) => e.from === selecionado))
  const entrando = $derived(arestas.filter((e) => e.to === selecionado))

  /** Papeis presentes, para a legenda nao listar o que nao esta na tela. */
  const papeisVisiveis = $derived([...new Set(nos.map((n) => n.role))] as Role[])

  /**
   * Tipos de ligacao presentes. A cor da aresta carrega informacao — buscar e
   * invocar nao sao a mesma coisa — e sem legenda ela vira enfeite.
   */
  const tiposVisiveis = $derived([...new Set(arestas.map((e) => e.kind))])

  const extraOrfas = $derived(
    grafo.metrics.extraUnreachable
      .map((id) => porId.get(id)?.name)
      .filter((n): n is string => n !== undefined),
  )

  const isoladas = $derived(
    grafo.metrics.isolated
      .map((id) => porId.get(id)?.name)
      .filter((n): n is string => n !== undefined),
  )

  function elementos(): ElementDefinition[] {
    const ns: ElementDefinition[] = nos.map((n) => ({
      data: {
        id: String(n.id),
        label: n.name,
        cor: ROLE_COLOR[n.role],
        // O tamanho conta a historia principal: quem abre mais caminhos e o
        // motor do deck, e tem que saltar aos olhos antes de qualquer leitura.
        tamanho: 18 + Math.min(n.outDegree, 12) * 3.5,
        extra: n.zone === 'extra' ? 'sim' : 'nao',
      },
    }))

    const es: ElementDefinition[] = arestas.map((e, i) => ({
      data: {
        id: `e${i}`,
        source: String(e.from),
        target: String(e.to),
        cor: COR_ARESTA[e.kind] ?? '#6e7681',
        largura: 1 + (e.confidence - 0.3) * 4,
      },
    }))

    // Pares medidos: sem seta, porque co-ocorrencia nao tem direcao, e
    // tracejados para nao se confundirem com caminho de acesso. Quem olha
    // tem de conseguir dizer "isto foi lido no texto" ou "isto foi contado
    // em decks" sem recorrer a legenda.
    const ms: ElementDefinition[] = medidos.map((m, i) => ({
      data: {
        id: `m${i}`,
        source: String(m.a),
        target: String(m.b),
        // Lift 1,5 fica fino, lift 6 ou mais fica cheio; acima disso o
        // traco so engordaria sem acrescentar informacao.
        largura: 1 + Math.min((m.lift - 1.5) / 4.5, 1) * 3,
      },
      classes: 'medida',
    }))

    return [...ns, ...es, ...ms]
  }

  async function montar() {
    const minha = ++geracao
    if (!cytoscape) {
      // Os tipos do cytoscape usam `export =`, entao o namespace nao declara
      // `default`, mas o modulo ESM que o Vite entrega em runtime expoe. O
      // `?? mod` cobre as duas formas sem depender de qual interop vigora.
      const mod = await import('cytoscape')
      const alvo = (mod as unknown as { default?: unknown }).default ?? mod
      cytoscape = alvo as (opcoes: CytoscapeOptions) => Core
    }
    if (minha !== geracao || !container) return

    cy?.destroy()
    // Instancia local: depois do `await`, o TypeScript nao consegue mais
    // garantir que o campo `cy` continua preenchido dentro dos callbacks.
    const inst = cytoscape({
      container,
      elements: elementos(),
      style: [
        {
          selector: 'node',
          style: {
            'background-color': 'data(cor)',
            width: 'data(tamanho)',
            height: 'data(tamanho)',
            label: 'data(label)',
            color: '#e6edf3',
            'font-size': 9,
            'text-valign': 'bottom',
            'text-margin-y': 3,
            // Nome de carta e longo ("Assault Blackwing - Kusanagi the
            // Gathering Storm") e, a 39 nos, os rotulos se empilham ate ficar
            // ilegivel. A elipse mantem o desenho limpo; o nome inteiro esta
            // no painel ao clicar.
            'text-wrap': 'ellipsis',
            'text-max-width': '84px',
            'text-outline-color': '#0d1117',
            'text-outline-width': 2,
            // Sem `min-zoomed-font-size`: com `fit` ligado o zoom final fica
            // abaixo de 1 e o limiar apagaria todos os nomes justo na vista
            // inicial, que e a unica que a maioria vai olhar.
          },
        },
        {
          // Extra deck com borda tracejada: sai do mesmo deck, mas nao se
          // compra — a distincao importa na leitura.
          selector: 'node[extra = "sim"]',
          style: { 'border-width': 2, 'border-color': '#8b949e', 'border-style': 'dashed' },
        },
        {
          selector: 'edge',
          style: {
            width: 'data(largura)',
            'line-color': 'data(cor)',
            'target-arrow-color': 'data(cor)',
            'target-arrow-shape': 'triangle',
            'arrow-scale': 0.7,
            'curve-style': 'bezier',
            opacity: 0.45,
          },
        },
        {
          selector: 'edge.medida',
          style: {
            width: 'data(largura)',
            'line-color': COR_MEDIDA,
            'line-style': 'dashed',
            'line-dash-pattern': [4, 4],
            'target-arrow-shape': 'none',
            'curve-style': 'bezier',
            opacity: 0.55,
          },
        },
        {
          selector: 'node:selected',
          style: { 'border-width': 3, 'border-color': '#e6edf3', 'border-style': 'solid' },
        },
        {
          // Realce do vizinho: ao clicar, o resto do grafo some de vista sem
          // sumir de fato, e a pergunta "o que esta carta alcanca?" responde
          // sozinha.
          selector: '.apagado',
          style: { opacity: 0.08 },
        },
        {
          selector: '.destaque',
          style: { opacity: 1 },
        },
      ],
      // `fit` e `padding` sao o que impede o grafo de vazar do quadro; sem
      // eles o cose acomoda os nos numa area maior que o container e metade
      // do deck fica fora da vista.
      layout: { ...LAYOUT, animate: false },
      minZoom: 0.2,
      maxZoom: 3,
      // Zoom pela roda fica desligado de proposito. O quadro tem 600px de
      // altura no meio de uma pagina que rola: com a roda capturada, quem
      // chega no grafo rolando para ler o resto fica preso nele. Arrastar
      // para deslocar continua valendo, e o zoom vai nos botoes.
      userZoomingEnabled: false,
      boxSelectionEnabled: false,
    })

    cy = inst

    inst.on('tap', 'node', (ev) => {
      selecionado = Number(ev.target.id())
      realcar()
    })
    inst.on('tap', (ev) => {
      if (ev.target === inst) {
        selecionado = null
        realcar()
      }
    })
  }

  /** Apaga o que nao for vizinho do no selecionado. */
  function realcar() {
    if (!cy) return
    cy.elements().removeClass('apagado destaque')
    if (selecionado === null) return
    const no = cy.getElementById(String(selecionado))
    const viz = no.closedNeighborhood()
    cy.elements().difference(viz).addClass('apagado')
    viz.addClass('destaque')
  }

  // Remonta quando o deck ou os filtros mudam. Para 39 nos o custo e
  // irrelevante e evita todo o estado incremental que daria bug.
  $effect(() => {
    void grafo
    void confianca
    void mostrarExtra
    void mostrarMedidos
    if (container) void montar()
    return () => {
      // Invalida qualquer montagem ainda em voo antes de soltar a instancia.
      geracao++
      cy?.destroy()
      cy = null
    }
  })

  function reorganizar() {
    cy?.layout({ ...LAYOUT, animate: true }).run()
  }

  function ampliar(fator: number) {
    if (!cy) return
    cy.zoom({ level: cy.zoom() * fator, renderedPosition: { x: cy.width() / 2, y: cy.height() / 2 } })
  }

  function ajustar() {
    cy?.fit(undefined, 24)
  }

  /**
   * O texto do nucleo ja comeca pelo tipo de acesso ("busca: ...", "invoca:
   * ..."), entao prefixar com o rotulo daqui so repetia a mesma palavra duas
   * vezes na mesma linha.
   */
  function motivo(e: GraphEdge): string {
    return e.reason
  }
</script>

<section class="rounded border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
  <header class="mb-3 flex flex-wrap items-center gap-4">
    <h2 class="text-lg font-semibold">Grafo de dependências</h2>
    <span class="text-sm text-[var(--color-apagado)]">
      {nos.length} cartas · {arestas.length} de {grafo.edges.length} ligações
    </span>

    <label class="ml-auto flex items-center gap-2 text-sm">
      Confiança ≥ {confianca.toFixed(2)}
      <input type="range" min="0.3" max="0.9" step="0.05" bind:value={confianca} class="w-32" />
    </label>

    <label class="flex items-center gap-2 text-sm">
      <input type="checkbox" bind:checked={mostrarExtra} />
      Extra deck
    </label>

    {#if grafo.corpus}
      <label class="flex items-center gap-2 text-sm">
        <input type="checkbox" bind:checked={mostrarMedidos} />
        Pares medidos
      </label>
    {/if}

    <div class="flex items-center gap-1">
      <button
        onclick={() => ampliar(1.3)}
        aria-label="Aproximar"
        class="rounded border border-[var(--color-borda)] px-2 py-1 text-sm hover:border-[var(--color-extender)]"
      >
        +
      </button>
      <button
        onclick={() => ampliar(1 / 1.3)}
        aria-label="Afastar"
        class="rounded border border-[var(--color-borda)] px-2 py-1 text-sm hover:border-[var(--color-extender)]"
      >
        −
      </button>
      <button
        onclick={ajustar}
        class="rounded border border-[var(--color-borda)] px-3 py-1 text-sm hover:border-[var(--color-extender)]"
      >
        Ajustar
      </button>
      <button
        onclick={reorganizar}
        class="rounded border border-[var(--color-borda)] px-3 py-1 text-sm hover:border-[var(--color-extender)]"
      >
        Reorganizar
      </button>
    </div>
  </header>

  <div class="grid gap-4 lg:grid-cols-[1fr_280px]">
    <div
      bind:this={container}
      class="h-[600px] rounded border border-[var(--color-borda)] bg-[var(--color-fundo)]"
    ></div>

    <aside class="space-y-4 text-sm">
      {#if noSelecionado}
        <div>
          <p class="font-medium">{noSelecionado.name}</p>
          <p class="text-[var(--color-apagado)]">
            {ROLE_LABEL[noSelecionado.role]} · {noSelecionado.copies}
            {noSelecionado.copies === 1 ? 'cópia' : 'cópias'}
          </p>
        </div>

        {#if saindo.length > 0}
          <div>
            <p class="mb-1 font-medium text-[var(--color-starter)]">
              Dá acesso a {saindo.length}
            </p>
            <ul class="space-y-1 text-[var(--color-apagado)]">
              {#each saindo as e (e.from + '-' + e.to + e.kind)}
                <li>
                  <span class="text-[var(--color-texto)]">{porId.get(e.to)?.name}</span>
                  <br />{motivo(e)}
                </li>
              {/each}
            </ul>
          </div>
        {/if}

        {#if entrando.length > 0}
          <div>
            <p class="mb-1 font-medium text-[var(--color-extender)]">
              Alcançada por {entrando.length}
            </p>
            <ul class="space-y-1 text-[var(--color-apagado)]">
              {#each entrando as e (e.from + '-' + e.to + e.kind)}
                <li><span class="text-[var(--color-texto)]">{porId.get(e.from)?.name}</span></li>
              {/each}
            </ul>
          </div>
        {/if}

        {#if saindo.length === 0 && entrando.length === 0}
          <p class="text-[var(--color-apagado)]">
            Nenhuma ligação neste nível de confiança. Baixe o corte para ver as
            inferências mais frouxas.
          </p>
        {/if}
      {:else}
        <div>
          <p class="mb-1 font-medium">Motores do deck</p>
          <ul class="space-y-1 text-[var(--color-apagado)]">
            {#each grafo.metrics.hubs.slice(0, 5) as h (h.id)}
              <li>
                <span class="text-[var(--color-texto)]">{h.name}</span>
                — {h.outDegree} saídas
              </li>
            {/each}
          </ul>
        </div>

        {#if extraOrfas.length > 0}
          <div>
            <p class="mb-1 font-medium text-[var(--color-garnet)]">Extra deck inalcançável</p>
            <p class="mb-1 text-xs text-[var(--color-apagado)]">
              Nada no main parece levar a estas cartas.
            </p>
            <ul class="text-[var(--color-apagado)]">
              {#each extraOrfas as nome (nome)}<li>{nome}</li>{/each}
            </ul>
          </div>
        {/if}

        {#if isoladas.length > 0}
          <div>
            <p class="mb-1 font-medium text-[var(--color-boardbreaker)]">Sem ligação</p>
            <ul class="text-[var(--color-apagado)]">
              {#each isoladas as nome (nome)}<li>{nome}</li>{/each}
            </ul>
          </div>
        {/if}

        <p class="text-xs text-[var(--color-apagado)]">
          Clique numa carta para isolar o que ela alcança.
        </p>
      {/if}
    </aside>
  </div>

  <footer class="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-[var(--color-apagado)]">
    {#each papeisVisiveis as r (r)}
      <span class="flex items-center gap-1">
        <span class="inline-block h-2 w-2 rounded-full" style:background={ROLE_COLOR[r]}></span>
        {ROLE_LABEL[r]}
      </span>
    {/each}
    <span class="mx-2 text-[var(--color-borda)]">|</span>

    {#each tiposVisiveis as k (k)}
      <span class="flex items-center gap-1">
        <span class="inline-block h-0.5 w-4" style:background={COR_ARESTA[k] ?? '#6e7681'}></span>
        {LABEL_ARESTA[k] ?? k}
      </span>
    {/each}

    {#if medidosNoDeck.length > 0}
      <span class="flex items-center gap-1">
        <span
          class="inline-block h-0 w-4"
          style:border-top="2px dashed {COR_MEDIDA}"
        ></span>
        medido em decks
      </span>
    {/if}

    <span class="ml-auto">Seta vai de quem dá acesso para quem é acessado.</span>
  </footer>

  {#if corpus}
    <p class="border-t border-[var(--color-borda)] px-4 py-3 text-xs text-[var(--color-apagado)]">
      {medidosNoDeck.length}
      {medidosNoDeck.length === 1
        ? 'par deste deck foi medido'
        : 'pares deste deck foram medidos'}
      em {corpus.size} decks{corpus.label ? ` (${corpus.label})` : ''}, de {corpus.pairsTested.toLocaleString(
        'pt-BR',
      )}
      pares examinados, com q ≤ {corpus.maxQ} e lift ≥ {corpus.minLift}. O traço tracejado não tem direção:
      diz que as duas andam juntas, não que uma leva à outra — e andar junto não é causa.
    </p>
  {/if}
</section>
