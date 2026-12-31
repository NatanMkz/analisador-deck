<script lang="ts">
  /**
   * De que o deck morre.
   *
   * Tres perguntas diferentes, e a ordem nao e arbitraria: primeiro o que
   * depende de voce (uma carta insubstituivel), depois o que depende do
   * oponente (handtraps), por fim o atrito mecanico do turno (a unica Normal
   * Summon). As tres sao condicionadas a "a mao funcionava": sem isso os
   * numeros nao se comparam entre si.
   */
  import { pct } from './roles'
  import type { VulnerabilityView } from '../../pkg/ygo_wasm'

  let { vuln }: { vuln: VulnerabilityView } = $props()

  /** Acima disto a carta deixa de ser importante e passa a ser indispensavel. */
  const CRITICO = 0.7

  const n = $derived(vuln.normalSummon)

  const criticos = $derived(vuln.failurePoints.filter((f) => f.dependency >= CRITICO))

  function corDependencia(d: number): string {
    if (d >= CRITICO) return 'var(--color-garnet)'
    if (d >= 0.4) return 'var(--color-boardbreaker)'
    return 'var(--color-extender)'
  }
</script>

<section class="rounded border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
  <header class="mb-4 flex flex-wrap items-baseline gap-x-3 gap-y-1">
    <h2 class="text-lg font-semibold">Vulnerabilidade</h2>
    <span class="text-sm text-[var(--color-apagado)]">
      mão jogável = <code class="text-[var(--color-texto)]">{vuln.combo}</code>, em
      {pct(vuln.playableRate)} das aberturas
    </span>
  </header>

  {#if vuln.playableRate <= 0}
    <p class="text-sm text-[var(--color-apagado)]">
      Nenhuma mão satisfaz a condição, então não há o que medir.
    </p>
  {:else}
    <div class="grid gap-6 lg:grid-cols-3">
      <!-- 1. O que depende de voce -->
      <div>
        <h3 class="mb-1 font-medium">Dependência de carta única</h3>
        <p class="mb-3 text-xs text-[var(--color-apagado)]">
          Das mãos que funcionavam, quantas param de funcionar sem esta carta.
        </p>

        {#if vuln.failurePoints.length === 0}
          <p class="text-sm text-[var(--color-apagado)]">Nenhuma carta é insubstituível.</p>
        {:else}
          <ul class="space-y-2 text-sm">
            {#each vuln.failurePoints.slice(0, 8) as f (f.card)}
              <li>
                <div class="flex items-baseline justify-between gap-2">
                  <span class="truncate" title={f.name ?? String(f.card)}>
                    {f.name ?? `<${f.card}>`}
                  </span>
                  <span class="shrink-0 tabular-nums text-[var(--color-apagado)]">
                    {f.copies}x · {pct(f.dependency)}
                  </span>
                </div>
                <!--
                  Escala absoluta, de 0 a 100%, e nao relativa ao maior da
                  lista. Normalizar pelo maior faria tres cartas de 19%
                  aparecerem com a barra cheia: o olho leria dependencia
                  total onde o numero diz o contrario. A marca fixa em 70%
                  da a referencia que torna a leitura imediata.
                -->
                <div class="relative mt-1 h-1 rounded bg-[var(--color-borda)]">
                  <div
                    class="h-1 rounded"
                    style:width="{f.dependency * 100}%"
                    style:background={corDependencia(f.dependency)}
                  ></div>
                  <div
                    class="absolute top-0 h-1 w-px bg-[var(--color-apagado)]"
                    style:left="{CRITICO * 100}%"
                    title="limiar de {pct(CRITICO)}"
                  ></div>
                </div>
              </li>
            {/each}
          </ul>

          <p class="mt-3 text-xs text-[var(--color-apagado)]">
            {#if criticos.length > 0}
              <span class="text-[var(--color-garnet)]"
                >{criticos.length}
                {criticos.length === 1 ? 'carta passa' : 'cartas passam'} de {pct(CRITICO)}:
                o deck está apoiado nela{criticos.length === 1 ? '' : 's'}.</span>
            {:else}
              Nenhuma passa de {pct(CRITICO)} — as peças são intercambiáveis entre si.
            {/if}
          </p>
        {/if}
      </div>

      <!-- 2. O que depende do oponente -->
      <div>
        <h3 class="mb-1 font-medium">Handtraps do oponente</h3>
        <p class="mb-3 text-xs text-[var(--color-apagado)]">
          Das mãos que funcionavam, quantas são atingidas.
        </p>

        <ul class="space-y-3 text-sm">
          {#each vuln.handtraps as h (h.handtrap)}
            <li>
              <div class="flex items-baseline justify-between gap-2">
                <span>
                  {h.label}
                  <span
                    class="ml-1 text-xs"
                    style:color={h.kind === 'breaks'
                      ? 'var(--color-garnet)'
                      : 'var(--color-boardbreaker)'}
                  >
                    {h.kind === 'breaks' ? 'quebra' : 'expõe'}
                  </span>
                </span>
                <span class="shrink-0 tabular-nums">{pct(h.ratioOfPlayable)}</span>
              </div>

              <!--
                O texto do modelo fica visivel, nao escondido atras de um
                clique. Cada numero destes vem de uma aproximacao com limite
                conhecido, e mostrar o numero sem a ressalva seria vender
                precisao que a heuristica nao tem.
              -->
              <p class="mt-1 text-xs leading-snug text-[var(--color-apagado)]">{h.model}</p>

              {#if h.isCeiling}
                <p class="mt-1 text-xs leading-snug text-[var(--color-boardbreaker)]">
                  Teto, não estimativa: a condição de mão jogável depende do grupo
                  que esta handtrap ataca, então removê-lo inteiro quebra por
                  definição.
                </p>
              {/if}
            </li>
          {/each}
        </ul>
      </div>

      <!-- 3. O atrito mecanico do turno -->
      <div>
        <h3 class="mb-1 font-medium">Disputa pela Normal Summon</h3>
        <p class="mb-3 text-xs text-[var(--color-apagado)]">
          {n.cards.length} cartas distintas, {n.competingCopies} cópias disputando a única
          Normal Summon do turno, em mão de {n.handSize}.
        </p>

        {#if n.competingCopies === 0}
          <p class="text-sm text-[var(--color-apagado)]">
            Nenhuma carta do deck depende da Normal Summon.
          </p>
        {:else}
          <dl class="space-y-1 text-sm">
            <div class="flex justify-between gap-2">
              <dt class="text-[var(--color-apagado)]">nenhuma na mão</dt>
              <dd class="tabular-nums">{pct(n.chanceNone)}</dd>
            </div>
            <div class="flex justify-between gap-2">
              <dt class="text-[var(--color-apagado)]">exatamente uma</dt>
              <dd class="tabular-nums text-[var(--color-starter)]">{pct(n.chanceExactlyOne)}</dd>
            </div>
            <div class="flex justify-between gap-2">
              <dt class="text-[var(--color-apagado)]">duas ou mais</dt>
              <dd class="tabular-nums text-[var(--color-garnet)]">{pct(n.chanceTwoOrMore)}</dd>
            </div>
            <div class="mt-2 flex justify-between gap-2 border-t border-[var(--color-borda)] pt-2">
              <dt class="text-[var(--color-apagado)]">cópias mortas por mão</dt>
              <dd class="tabular-nums">{n.expectedDeadCopies.toFixed(2)}</dd>
            </div>
          </dl>

          <p class="mt-3 text-xs text-[var(--color-apagado)]">
            Com duas ou mais em mão, uma delas não vai ser invocada neste turno.
            Esta parte é hipergeométrica exata, não simulada.
          </p>
        {/if}
      </div>
    </div>

    <p class="mt-4 text-xs text-[var(--color-apagado)]">
      {vuln.iterations.toLocaleString('pt-BR')} mãos simuladas. Tudo acima está condicionado
      a “a mão funcionava”: é por isso que os três blocos se comparam entre si.
    </p>
  {/if}
</section>
