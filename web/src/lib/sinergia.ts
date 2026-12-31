/**
 * Carrega a tabela de sinergia que o CLI exporta, se houver uma.
 *
 * O arquivo e opcional por natureza: nao ha corpus no repositorio, porque as
 * listas de torneio das fontes obvias nao podem ser redistribuidas. Quem
 * tiver decks gera a sua com `ygo sinergia --exportar web/public/sinergia.json`
 * e publica junto. Sem o arquivo o site funciona igual, menos essa camada.
 */
import type { SynergyTableInput } from '../../pkg/ygo_wasm'

const CAMINHO = `${import.meta.env.BASE_URL}sinergia.json`

let cache: Promise<SynergyTableInput | null> | null = null

/** Erro de formato, separado de "nao existe", que nao e erro. */
export class SinergiaInvalida extends Error {}

async function buscar(): Promise<SynergyTableInput | null> {
  let r: Response
  try {
    r = await fetch(CAMINHO)
  } catch {
    // Offline ou rede caida: a tabela e um extra, nao vale derrubar a pagina.
    return null
  }
  // 404 e o caso normal de quem nao gerou tabela nenhuma.
  if (r.status === 404) return null
  if (!r.ok) throw new SinergiaInvalida(`sinergia.json respondeu ${r.status}`)

  // Servidor com fallback de SPA — o dev server do Vite, entre outros —
  // devolve o index.html para qualquer caminho que nao existe, com 200.
  // HTML num caminho .json quer dizer "nao tem arquivo", e nao "o arquivo
  // esta corrompido": avisar aqui assustaria todo mundo que simplesmente
  // nao gerou tabela nenhuma, que e o caso comum.
  const tipo = r.headers.get('content-type') ?? ''
  if (!tipo.includes('json')) return null

  let bruto: unknown
  try {
    bruto = await r.json()
  } catch (e) {
    throw new SinergiaInvalida(`sinergia.json nao e JSON valido: ${e}`)
  }

  // Checagem rasa de forma. A validacao que importa — versao e coerencia —
  // acontece no Rust; aqui so se evita mandar lixo pelo worker.
  const t = bruto as Partial<SynergyTableInput>
  if (typeof t?.version !== 'number' || !Array.isArray(t?.pairs)) {
    throw new SinergiaInvalida('sinergia.json nao tem o formato esperado')
  }
  return bruto as SynergyTableInput
}

/** Busca uma vez por sessao; chamadas seguintes reaproveitam a promessa. */
export function carregarSinergia(): Promise<SynergyTableInput | null> {
  cache ??= buscar()
  return cache
}
