<script lang="ts">
  /**
   * Trocas de uma copia que melhoram a consistencia.
   *
   * Fica atras de um botao, e nao roda junto da analise, porque e a operacao
   * mais cara da ferramenta: avalia centenas de variantes por passo, e o
   * WASM do navegador roda num nucleo so.
   */
  import { pct } from './roles'
  import type { OptimizationView } from '../../pkg/ygo_wasm'

  let {
    resultado,
    calculando = false,
    temSide,
    onRodar,
  }: {
    resultado: OptimizationView | null
    calculando?: boolean
    temSide: boolean
    onRodar: (incluirSide: boolean, permitirEsvaziar: boolean) => void
  } = $props()

  let incluirSide = $state(false)
  let permitirEsvaziar = $state(false)

  function pp(v: number): string {
    return `${v >= 0 ? '+' : ''}${(v * 100).toFixed(2)} pp`
  }
</script>

<section class="rounded border border-[var(--color-borda)] bg-[var(--color-painel)] p-4">
  <header class="mb-3">
    <div class="flex flex-wrap items-baseline gap-x-3 gap-y-1">
      <h2 class="text-lg font-semibold">Otimizador</h2>
      <span class="text-sm text-[var(--color-apagado)]">
        troca uma cópia de cada vez, enquanto o ganho sobreviver ao ruído
      </span>
    </div>

    <div class="mt-3 flex flex-wrap items-center gap-3">
      <button
        type="button"
        onclick={() => onRodar(incluirSide, permitirEsvaziar)}
        disabled={calculando}
        class="rounded border border-[var(--color-borda)] px-3 py-1 text-sm
               enabled:hover:border-[var(--color-extender)] disabled:opacity-40"
      >
        {calculando ? 'Procurando…' : resultado ? 'Procurar de novo' : 'Procurar trocas'}
      </button>

      {#if temSide}
        <label class="flex items-center gap-1.5 text-sm text-[var(--color-apagado)]">
          <input type="checkbox" bind:checked={incluirSide} />
          considerar o side deck
        </label>
      {/if}

      <label class="flex items-center gap-1.5 text-sm text-[var(--color-apagado)]">
        <input type="checkbox" bind:checked={permitirEsvaziar} />
        deixar zerar um grupo
      </label>
    </div>

    {#if calculando}
      <p class="mt-2 text-xs text-[var(--color-apagado)]">
        É a conta mais pesada daqui — alguns segundos, num núcleo só.
      </p>
    {/if}
  </header>

  {#if resultado}
    <p class="mb-3 text-xs text-[var(--color-apagado)]">
      Objetivo:
      {#each resultado.objective as t, i (t.label)}
        {i > 0 ? ' · ' : ''}<span class="text-[var(--color-texto)]"
          >{t.direction === 'maximize' ? 'max' : 'min'} {t.label}</span>
      {/each}
      . Candidatas a entrar: {incluirSide
        ? 'cartas do side deck'
        : 'as que já estão no main (ajuste de ratios)'}.
    </p>

    {#if resultado.steps.length === 0}
      <p class="text-sm">
        Nenhuma troca melhorou o deck — {resultado.stopLabel}.
      </p>
      {#if resultado.blockedByEmptying}
        <p class="mt-1 text-xs text-[var(--color-apagado)]">
          Trocas que zerariam um grupo do objetivo foram descartadas. Marque
          “deixar zerar um grupo” para considerá-las.
        </p>
      {/if}
    {:else}
      <ol class="space-y-3">
        {#each resultado.steps as s, i (`${i}-${s.remove}-${s.add}`)}
          <li class="rounded border border-[var(--color-borda)] p-3">
            <div class="flex flex-wrap items-baseline justify-between gap-2">
              <span class="text-sm">
                <span class="text-[var(--color-garnet)]">−1</span>
                {s.removeName}
                <span class="mx-1 text-[var(--color-apagado)]">→</span>
                <span class="text-[var(--color-starter)]">+1</span>
                {s.addName}
              </span>
              <span class="shrink-0 text-xs text-[var(--color-apagado)] tabular-nums">
                score {s.scoreDelta >= 0 ? '+' : ''}{s.scoreDelta.toFixed(4)}
                (margem {s.scoreMargin.toFixed(4)})
              </span>
            </div>

            <ul class="mt-2 space-y-1 text-sm">
              {#each s.terms as t (t.label)}
                <li class="flex flex-wrap items-baseline gap-x-2">
                  <!--
                    A marca separa o que sobreviveu ao ruido do que e empate.
                    Sem ela um ganho de 0.1 pp com margem de 0.4 pp parece
                    resultado, e o otimizador vira gerador de superstição.
                  -->
                  <span
                    class="w-3 shrink-0 text-center text-xs"
                    style:color={t.significant
                      ? 'var(--color-starter)'
                      : 'var(--color-apagado)'}
                    title={t.significant
                      ? 'maior que a margem de erro'
                      : 'dentro da margem: empate estatístico'}
                  >
                    {t.significant ? '●' : '○'}
                  </span>
                  <span class="text-[var(--color-apagado)]">{t.label}</span>
                  <span class="tabular-nums">
                    {pct(t.before)} → {pct(t.after)}
                  </span>
                  <span
                    class="tabular-nums text-xs"
                    style:color={t.weight * t.delta > 0
                      ? 'var(--color-starter)'
                      : 'var(--color-apagado)'}
                  >
                    {pp(t.delta)}
                  </span>
                </li>
              {/each}
            </ul>

            {#if s.emptiedGroups.length > 0}
              <p class="mt-2 text-xs text-[var(--color-boardbreaker)]">
                Zera o grupo {s.emptiedGroups.join(', ')}.
              </p>
            {/if}
          </li>
        {/each}
      </ol>

      <div class="mt-3 flex flex-wrap items-baseline justify-between gap-2 text-sm">
        <span>
          score {resultado.initialScore.toFixed(4)} → {resultado.finalScore.toFixed(4)}
          <span class="text-[var(--color-starter)]">
            ({resultado.scoreDelta >= 0 ? '+' : ''}{resultado.scoreDelta.toFixed(4)})
          </span>
        </span>
        <span class="text-xs text-[var(--color-apagado)]">
          parou: {resultado.stopLabel}
        </span>
      </div>

      {#if resultado.blockedByEmptying}
        <p class="mt-1 text-xs text-[var(--color-apagado)]">
          Trocas que zerariam um grupo do objetivo foram descartadas. Marque
          “deixar zerar um grupo” para considerá-las.
        </p>
      {/if}
    {/if}

    <p class="mt-3 text-xs text-[var(--color-apagado)]">
      ● sobreviveu à margem de erro, ○ empate estatístico. Todas as variantes
      usam a mesma semente, então os deltas se comparam entre si. O deck não é
      alterado — isto é uma sugestão para você avaliar.
    </p>
  {:else if !calculando}
    <p class="text-sm text-[var(--color-apagado)]">
      Procura, por tentativa, trocas que aumentem a chance de abrir com starter
      e diminuam a de comprar carta morta. Nada é alterado no seu deck.
    </p>
  {/if}
</section>
