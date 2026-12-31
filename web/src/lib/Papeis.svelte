<script lang="ts">
  /**
   * Correcao manual da classificacao.
   *
   * Fica junto da entrada do deck, e nao dentro de uma secao de resultado,
   * porque muda todas as secoes de uma vez: taxa de abertura, papeis,
   * vulnerabilidade, otimizador e as cores do grafo leem o mesmo papel.
   */
  import { untrack } from 'svelte'
  import { analyzer } from './analyzer'

  let {
    valor,
    aplicando = false,
    onAplicar,
  }: {
    valor: string
    aplicando?: boolean
    onAplicar: (texto: string) => void
  } = $props()

  let rascunho = $state(untrack(() => valor))
  let erro = $state<string | null>(null)
  /**
   * Quantas correcoes estao EM VIGOR, contadas de `valor` e nao do rascunho.
   *
   * O selo fica ao lado dos numeros que essas correcoes produziram; contar o
   * rascunho faria ele dizer "nenhuma" enquanto a analise abaixo mostra o
   * resultado de duas — duas afirmacoes opostas na mesma tela.
   */
  let quantas = $state(0)
  let papeis = $state<string[]>([])
  let aberto = $state(false)

  $effect(() => {
    analyzer.overrideRoles().then((r) => (papeis = r))
  })

  $effect(() => {
    const aplicado = valor
    let cancelado = false
    analyzer.checkOverrides(aplicado).then((r) => {
      if (!cancelado) quantas = r.ok ? r.count : 0
    })
    return () => {
      cancelado = true
    }
  })

  /** Validar e so um parse; da para conferir a cada tecla. */
  $effect(() => {
    const texto = rascunho
    let cancelado = false
    const t = setTimeout(async () => {
      const r = await analyzer.checkOverrides(texto)
      if (cancelado) return
      erro = r.ok ? null : (r.error ?? 'correção inválida')
    }, 180)
    return () => {
      cancelado = true
      clearTimeout(t)
    }
  })

  const alterado = $derived(rascunho.trim() !== valor.trim())
  const podeAplicar = $derived(!erro && alterado && !aplicando)

  const EXEMPLO = `# uma por linha: passcode ou nome em inglês = papel
Bingo Machine, Go!!! = starter
Blue-Eyes White Dragon = filler`
</script>

<div class="rounded border border-[var(--color-borda)] bg-[var(--color-painel)]">
  <button
    type="button"
    onclick={() => (aberto = !aberto)}
    class="flex w-full items-center justify-between px-3 py-2 text-left text-sm"
    aria-expanded={aberto}
  >
    <span>
      Corrigir papéis
      <span class="ml-1 text-xs text-[var(--color-apagado)]">
        {#if quantas > 0}
          {quantas} {quantas === 1 ? 'correção ativa' : 'correções ativas'}
        {:else}
          a heurística erra; aqui você manda
        {/if}
      </span>
    </span>
    <span class="text-[var(--color-apagado)]">{aberto ? '−' : '+'}</span>
  </button>

  {#if aberto}
    <div class="border-t border-[var(--color-borda)] p-3">
      <textarea
        bind:value={rascunho}
        rows="5"
        spellcheck="false"
        placeholder={EXEMPLO}
        class="w-full resize-y rounded border bg-[var(--color-fundo)] px-2 py-1 font-mono text-xs
               text-[var(--color-texto)] outline-none focus:border-[var(--color-extender)]"
        style:border-color={erro ? 'var(--color-garnet)' : 'var(--color-borda)'}
      ></textarea>

      {#if erro}
        <p class="mt-2 text-xs text-[var(--color-garnet)]">{erro}</p>
      {/if}

      <div class="mt-2 flex flex-wrap items-center gap-3">
        <button
          type="button"
          onclick={() => onAplicar(rascunho)}
          disabled={!podeAplicar}
          class="rounded border border-[var(--color-borda)] px-3 py-1 text-sm
                 enabled:hover:border-[var(--color-extender)] disabled:opacity-40"
        >
          {aplicando ? 'Analisando…' : 'Aplicar e reanalisar'}
        </button>
        {#if rascunho.trim() !== ''}
          <button
            type="button"
            onclick={() => (rascunho = '')}
            class="text-sm text-[var(--color-apagado)] underline-offset-2 hover:underline"
          >
            limpar
          </button>
        {/if}
      </div>

      <p class="mt-2 text-xs text-[var(--color-apagado)]">
        Papéis: {papeis.join(', ')}. O passcode ganha do nome quando os dois
        apontam para a mesma carta. Linhas começando por <code>#</code> são
        comentário — use para registrar por que você discordou da heurística.
      </p>
    </div>
  {/if}
</div>
