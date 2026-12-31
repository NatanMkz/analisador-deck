<script lang="ts">
  /**
   * O deck como ele e olhado: as cartas, em ordem, com imagem.
   *
   * Sobre as imagens: a YGOPRODeck pede que nao se faca hotlink e que cada
   * imagem seja puxada uma vez e guardada. As cartas do deck de exemplo —
   * as unicas que todo visitante carrega — estao em public/cartas/ e saem
   * do proprio dominio. Um deck colado pode ter carta que nao esta ali, e
   * essa cai na YGOPRODeck: e uma vez por visitante, nao a cada visita.
   *
   * Para as que vem de fora vale o mesmo cuidado de antes: `cards_small` em
   * vez da arte cheia e `loading="lazy"`, para buscar so o que entra na
   * tela. Veja o README e scripts/baixar-imagens.mjs.
   */
  import type { Card, Deck, Frame, Supertype } from '../../pkg/ygo_wasm'
  import { CARTAS_LOCAIS } from './cartas-locais'

  let { deck, cards }: { deck: Deck; cards: Card[] } = $props()

  const porId = $derived(new Map(cards.map((c) => [c.id, c])))

  /** Monstro, magica, armadilha: a ordem em que todo mundo le um deck. */
  const ORDEM: Record<Supertype, number> = { monster: 0, spell: 1, trap: 2 }

  /**
   * No extra deck todo mundo e monstro, entao supertipo nao separa nada. O
   * que separa e a moldura, e e assim que a carta e procurada: "cade meu
   * link?", nao "cade meu monstro?".
   */
  const ORDEM_EXTRA: Partial<Record<Frame, number>> = {
    fusion: 0,
    synchro: 1,
    xyz: 2,
    link: 3,
  }

  const ROTULO: Record<Supertype, string> = {
    monster: 'monstros',
    spell: 'mágicas',
    trap: 'armadilhas',
  }

  /**
   * Agrupa por supertipo sem embaralhar o resto.
   *
   * A ordenacao e estavel e usa a primeira aparicao de cada passcode como
   * criterio secundario: assim as copias de uma carta ficam lado a lado, que
   * e como a pessoa espera ver, sem precisar ordenar por nome e perder a
   * ordem em que ela montou o deck.
   */
  function ordenar(ids: number[], porMoldura = false): number[] {
    const primeira = new Map<number, number>()
    ids.forEach((id, i) => {
      if (!primeira.has(id)) primeira.set(id, i)
    })
    // Carta que a base nao conhece vai para o fim, em vez de fingir um tipo
    // que ninguem verificou.
    const chave = (id: number): number => {
      const c = porId.get(id)
      if (!c) return 9
      return porMoldura ? (ORDEM_EXTRA[c.frame] ?? 8) : ORDEM[c.supertype]
    }
    return [...ids].sort((a, b) => {
      const d = chave(a) - chave(b)
      return d !== 0 ? d : (primeira.get(a) ?? 0) - (primeira.get(b) ?? 0)
    })
  }

  function contar(ids: number[]): string {
    const n: Record<string, number> = {}
    for (const id of ids) {
      const c = porId.get(id)
      if (c) n[c.supertype] = (n[c.supertype] ?? 0) + 1
    }
    return (['monster', 'spell', 'trap'] as Supertype[])
      .filter((s) => n[s])
      .map((s) => `${n[s]} ${ROTULO[s]}`)
      .join(' · ')
  }

  const main = $derived(ordenar(deck.main))
  const extra = $derived(ordenar(deck.extra, true))
  const side = $derived(ordenar(deck.side))

  function imagem(id: number): string {
    return CARTAS_LOCAIS.has(id)
      ? `${import.meta.env.BASE_URL}cartas/${id}.jpg`
      : `https://images.ygoprodeck.com/images/cards_small/${id}.jpg`
  }

  /** Quantas cartas desta tela ainda precisam sair da YGOPRODeck. */
  const deFora = $derived(
    new Set(
      [...deck.main, ...deck.extra, ...deck.side].filter(
        (id) => !CARTAS_LOCAIS.has(id),
      ),
    ).size,
  )

  /** Resolve aqui para o template nao precisar de `{@const}` no laco. */
  function montar(titulo: string, ids: number[], detalhe = '') {
    return {
      titulo,
      detalhe,
      total: ids.length,
      cartas: ids.map((id) => ({ id, carta: porId.get(id) })),
    }
  }

  const zonas = $derived(
    [
      montar('Main deck', main, contar(main)),
      // Sem detalhe: "15 monstros" num extra deck nao diz nada.
      montar('Extra deck', extra),
      montar('Side deck', side, contar(side)),
    ].filter((z) => z.total > 0),
  )
</script>

<section class="rounded border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
  <h2 class="mb-1 text-lg font-semibold">As cartas</h2>
  <p class="mb-4 text-xs text-[var(--color-apagado)]">
    {deFora === 0
      ? 'Imagens servidas deste site. O número no canto marca o limite da banlist.'
      : `${deFora} ${deFora === 1 ? 'carta vem' : 'cartas vêm'} da YGOPRODeck, carregada${deFora === 1 ? '' : 's'} sob demanda. O número no canto marca o limite da banlist.`}
  </p>

  {#each zonas as zona (zona.titulo)}
    <div class="mb-5 last:mb-0">
      <h3 class="mb-2 flex flex-wrap items-baseline gap-x-2 text-sm font-medium">
        {zona.titulo}
        <span class="text-xs font-normal text-[var(--color-apagado)]">
          {zona.total} cartas{zona.detalhe ? ` · ${zona.detalhe}` : ''}
        </span>
      </h3>

      <ul class="grid grid-cols-[repeat(auto-fill,minmax(62px,1fr))] gap-1.5">
        {#each zona.cartas as { id, carta: c }, i (`${i}-${id}`)}
          <li class="relative">
            {#if c}
              <img
                src={imagem(id)}
                alt={c.name}
                title={c.name}
                loading="lazy"
                decoding="async"
                width="62"
                height="90"
                class="w-full rounded-sm"
              />
              {#if c.limit !== undefined && c.limit < 3}
                <!--
                  Limitada ou semi-limitada. Mostrar so quando restringe
                  evita um selo "3" em 90% das cartas, que nao informa nada.
                -->
                <span
                  class="absolute bottom-0.5 left-0.5 flex h-4 w-4 items-center justify-center
                         rounded-full bg-black/80 text-[10px] text-[var(--color-texto)]"
                  title="limite da banlist: {c.limit}"
                >
                  {c.limit}
                </span>
              {/if}
            {:else}
              <div
                class="flex h-[90px] w-full items-center justify-center rounded-sm border
                       border-dashed border-[var(--color-borda)] px-1 text-center text-[9px]
                       leading-tight text-[var(--color-apagado)]"
                title="passcode {id}: a base nao conhece esta carta"
              >
                {id}
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    </div>
  {/each}
</section>
