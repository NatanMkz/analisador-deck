/**
 * Acesso a YGOPRODeck a partir do browser.
 *
 * O WASM nao faz rede de proposito: o nucleo Rust e livre de I/O. Entao e aqui
 * que as cartas sao buscadas, e o resultado e passado para a analise.
 *
 * A API e publica, sem chave, e permite CORS.
 */

const BASE = 'https://db.ygoprodeck.com/api/v7/cardinfo.php'

/** Quantos passcodes por requisicao; lotes moderados evitam URLs gigantes. */
const BATCH = 100

const CACHE_KEY = 'ygo-cards-v1'

/**
 * A carta vem do pacote gerado pelo wasm-pack, nao redeclarada aqui.
 *
 * Manter uma copia a mao ja introduziu um bug real: `frame` ficou como
 * `string` em vez do union `Frame`, e os dois tipos divergiram em
 * silencio. O sentido da tsify e haver uma unica fonte de verdade, no
 * Rust, e o TypeScript sair dela.
 */
import type { Attribute, Card, Frame, Supertype } from '../../pkg/ygo_wasm'

export type { Card }

interface ApiCard {
  id: number
  name: string
  type: string
  desc: string
  archetype?: string
  attribute?: string
  race?: string
  level?: number
  linkval?: number
  atk?: number
  def?: number
  banlist_info?: { ban_tcg?: string }
  card_images?: { id: number }[]
}

function supertypeOf(t: string): Supertype {
  const s = t.toLowerCase()
  if (s.includes('spell')) return 'spell'
  if (s.includes('trap')) return 'trap'
  return 'monster'
}

/**
 * Deduz a moldura. A ordem importa: "Pendulum Effect Fusion Monster" e uma
 * fusao, nao um pendulo, entao as molduras de extra deck vem primeiro.
 */
function frameOf(t: string): Frame {
  const s = t.toLowerCase()
  const extraDeck: Frame[] = ['fusion', 'synchro', 'xyz', 'link', 'ritual', 'pendulum']
  for (const f of extraDeck) {
    if (s.includes(f)) return f
  }
  if (s.includes('spell')) return 'spell'
  if (s.includes('trap')) return 'trap'
  if (s.includes('token')) return 'token'
  if (s.includes('normal')) return 'normal'
  return 'effect'
}

/** Converte a banlist textual em numero de copias permitidas. */
/** Converte a banlist textual em numero de copias permitidas. */
function limitOf(c: ApiCard): number | undefined {
  switch (c.banlist_info?.ban_tcg) {
    case 'Banned':
      return 0
    case 'Limited':
      return 1
    case 'Semi-Limited':
      return 2
    default:
      return undefined
  }
}

const ATTRIBUTES: Attribute[] = ['DARK', 'LIGHT', 'EARTH', 'WATER', 'FIRE', 'WIND', 'DIVINE']

/** A API manda o atributo como texto livre; so aceitamos os validos. */
function attributeOf(raw?: string): Attribute | undefined {
  const up = raw?.toUpperCase()
  return ATTRIBUTES.find((a) => a === up)
}

function toCard(c: ApiCard): Card {
  return {
    id: c.id,
    name: c.name,
    supertype: supertypeOf(c.type),
    frame: frameOf(c.type),
    desc: c.desc ?? '',
    archetype: c.archetype ?? undefined,
    attribute: attributeOf(c.attribute),
    race: c.race ?? undefined,
    // Link monsters nao tem nivel; o rating cumpre o papel.
    level: c.level ?? c.linkval ?? undefined,
    atk: c.atk ?? undefined,
    def: c.def ?? undefined,
    limit: limitOf(c),
  }
}

function loadCache(): Map<number, Card> {
  try {
    const raw = localStorage.getItem(CACHE_KEY)
    if (!raw) return new Map()
    return new Map(Object.entries(JSON.parse(raw)).map(([k, v]) => [Number(k), v as Card]))
  } catch {
    // Cache corrompido nao e motivo para falhar: descarta e rebusca.
    return new Map()
  }
}

function saveCache(cards: Map<number, Card>): void {
  try {
    localStorage.setItem(CACHE_KEY, JSON.stringify(Object.fromEntries(cards)))
  } catch {
    // Quota estourada: seguir sem cache e melhor que quebrar a analise.
  }
}

/**
 * Busca as cartas dos passcodes dados, usando cache local para o que ja veio.
 *
 * Devolve tambem os passcodes que a API nao reconheceu, para a interface poder
 * avisar em vez de analisar um deck pela metade em silencio.
 */
export async function fetchCards(
  ids: number[],
): Promise<{ cards: Card[]; unknown: number[] }> {
  const cache = loadCache()
  const unique = [...new Set(ids)]
  const missing = unique.filter((id) => !cache.has(id))

  for (let i = 0; i < missing.length; i += BATCH) {
    const lote = missing.slice(i, i + BATCH)
    const resp = await fetch(`${BASE}?id=${lote.join(',')}`)

    // A API devolve 400 quando nenhum id do lote existe; nao e erro fatal.
    if (resp.status === 400) continue
    if (!resp.ok) throw new Error(`A API respondeu com status ${resp.status}`)

    const body: { data?: ApiCard[] } = await resp.json()
    for (const apiCard of body.data ?? []) {
      const card = toCard(apiCard)
      // Indexa sob todos os passcodes conhecidos: arte alternativa tem id
      // proprio, e decklists costumam referenciar justamente a alternativa.
      const todos = new Set([apiCard.id, ...(apiCard.card_images ?? []).map((i) => i.id)])
      for (const id of todos) cache.set(id, card)
    }
  }

  saveCache(cache)

  return {
    cards: unique.map((id) => cache.get(id)).filter((c): c is Card => c !== undefined),
    unknown: unique.filter((id) => !cache.has(id)),
  }
}
