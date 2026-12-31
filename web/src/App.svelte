<script lang="ts">
  import { analyzer } from './lib/analyzer'
  import { fetchCards } from './lib/api'
  import { ROLE_COLOR, ROLE_LABEL, pct } from './lib/roles'
  import type { DeckAnalysis } from '../pkg/ygo_wasm'

  let ydk = $state('')
  let iteracoes = $state(100_000)
  let analise = $state<DeckAnalysis | null>(null)
  let mao = $state<{ id: number; nome: string }[]>([])
  let carregando = $state(false)
  let erro = $state<string | null>(null)
  let duracao = $state(0)

  /** Nome por passcode, para traduzir a mao e as classificacoes. */
  let nomes = $state(new Map<number, string>())

  // A leitura so e util quando ha starter; derivar evita recalcular na marra.
  const starter = $derived(analise?.opening.find((o) => o.role === 'starter') ?? null)
  const garnet = $derived(analise?.opening.find((o) => o.role === 'garnet') ?? null)

  /** Classificacoes que o usuario deveria conferir: a heuristica erra. */
  const duvidosas = $derived(
    (analise?.classifications ?? []).filter((c) => c.confidence < 0.6).slice(0, 10),
  )

  async function analisar() {
    if (!ydk.trim()) return
    carregando = true
    erro = null
    const inicio = performance.now()

    try {
      const deck = await analyzer.parse(ydk)
      const ids = [...deck.main, ...deck.extra, ...deck.side]

      const { cards } = await fetchCards(ids)
      nomes = new Map(cards.map((c) => [c.id, c.name]))

      analise = await analyzer.analyze(deck, cards, iteracoes)
      duracao = Math.round(performance.now() - inicio)
      await sortearMao()
    } catch (e) {
      erro = e instanceof Error ? e.message : String(e)
      analise = null
    } finally {
      carregando = false
    }
  }

  async function sortearMao() {
    const deck = await analyzer.parse(ydk)
    const ids = await analyzer.hand(deck.main, 5, Math.floor(Math.random() * 2 ** 32))
    mao = ids.map((id) => ({ id, nome: nomes.get(id) ?? `<${id}>` }))
  }

  async function carregarExemplo() {
    const r = await fetch('./blue-eyes.ydk')
    ydk = await r.text()
    await analisar()
  }

  function aoSoltar(e: DragEvent) {
    e.preventDefault()
    const arquivo = e.dataTransfer?.files[0]
    if (!arquivo) return
    arquivo.text().then((t) => {
      ydk = t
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
    role="region"
    aria-label="Entrada do deck"
  >
    <textarea
      bind:value={ydk}
      rows="7"
      placeholder="Cole aqui o conteúdo do .ydk, ou arraste o arquivo para esta área"
      class="w-full resize-y rounded border border-[var(--color-borda)] bg-[var(--color-fundo)] p-3 font-mono text-sm outline-none focus:border-[var(--color-extender)]"
    ></textarea>

    <div class="mt-3 flex flex-wrap items-center gap-3">
      <button
        onclick={analisar}
        disabled={carregando || !ydk.trim()}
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

    {#if erro}
      <p class="mt-3 rounded border border-[var(--color-garnet)] p-2 text-sm text-[var(--color-garnet)]">
        {erro}
      </p>
    {/if}
  </section>

  {#if analise}
    {@const c = analise.composition}

    <section class="mt-6 grid gap-4 sm:grid-cols-3">
      <div class="rounded-lg border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
        <h2 class="mb-2 text-sm font-semibold text-[var(--color-apagado)]">Composição</h2>
        <p class="tabular text-2xl font-bold">{c.mainSize}</p>
        <p class="text-sm text-[var(--color-apagado)]">
          {c.monsters} monstros · {c.spells} mágicas · {c.traps} armadilhas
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
