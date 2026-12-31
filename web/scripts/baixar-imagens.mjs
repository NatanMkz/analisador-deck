// Baixa as imagens das cartas dos decks que o site carrega sozinho e as guarda
// em public/cartas/, para servir do proprio dominio em vez de fazer hotlink.
//
// O guia da API da YGOPRODeck pede isso com todas as letras: "download and
// re-host the images yourself" e "only pull an image once and then store it
// locally", sob pena de bloqueio de IP. Entao este script e rodado a mao,
// nao no build: no CI ele puxaria as mesmas imagens a cada push, que e
// exatamente o comportamento que o guia desaconselha.
//
//   node scripts/baixar-imagens.mjs [deck.ydk ...]
//
// Imagem que ja esta em disco nao e baixada de novo. Para forcar, apague o
// arquivo. As imagens sao copyright 4K Media / Konami.

import { readFileSync, writeFileSync, existsSync, mkdirSync, readdirSync } from 'node:fs'
import { join, resolve, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'

const RAIZ = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const DESTINO = join(RAIZ, 'public', 'cartas')
const MANIFESTO = join(RAIZ, 'src', 'lib', 'cartas-locais.ts')
const PADRAO = [join(RAIZ, 'public', 'blue-eyes.ydk')]

/** Pausa entre requisicoes. Nao ha limite publicado para imagens; o da API e
 *  20/s, e aqui nao ha pressa nenhuma que justifique chegar perto disso. */
const INTERVALO_MS = 300

const espera = (ms) => new Promise((r) => setTimeout(r, ms))

/** Passcodes de um .ydk: linhas que sao so digitos, fora dos cabecalhos. */
function passcodes(caminho) {
  return readFileSync(caminho, 'utf8')
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => /^[0-9]+$/.test(l))
}

async function baixar(id) {
  const url = `https://images.ygoprodeck.com/images/cards_small/${id}.jpg`
  const r = await fetch(url, {
    headers: { 'User-Agent': 'analisador-deck (script de build, uso unico)' },
  })
  if (!r.ok) throw new Error(`HTTP ${r.status}`)
  const bytes = Buffer.from(await r.arrayBuffer())
  // So grava depois de ter tudo: arquivo pela metade passaria por "ja baixei"
  // na proxima execucao e nunca mais seria corrigido.
  writeFileSync(join(DESTINO, `${id}.jpg`), bytes)
  return bytes.length
}

const decks = process.argv.slice(2).length ? process.argv.slice(2) : PADRAO
mkdirSync(DESTINO, { recursive: true })

const ids = [...new Set(decks.flatMap(passcodes))].sort((a, b) => Number(a) - Number(b))
console.log(`${ids.length} cartas unicas em ${decks.length} deck(s).`)

let baixadas = 0
let pulos = 0
let bytes = 0
const falhas = []

for (const id of ids) {
  if (existsSync(join(DESTINO, `${id}.jpg`))) {
    pulos += 1
    continue
  }
  try {
    bytes += await baixar(id)
    baixadas += 1
    console.log(`  baixada ${id}`)
  } catch (e) {
    falhas.push(`${id}: ${e.message}`)
    console.error(`  FALHOU  ${id}: ${e.message}`)
  }
  await espera(INTERVALO_MS)
}

// O manifesto reflete o que esta em disco, nao o que foi pedido: uma carta
// que falhou nao pode entrar, senao o site aponta para um 404 local em vez de
// cair na reserva remota.
const emDisco = readdirSync(DESTINO)
  .filter((f) => f.endsWith('.jpg'))
  .map((f) => Number(f.slice(0, -4)))
  .sort((a, b) => a - b)

writeFileSync(
  MANIFESTO,
  `// Gerado por scripts/baixar-imagens.mjs — nao edite a mao.\n` +
    `// Passcodes cuja imagem esta em public/cartas/ e e servida daqui.\n` +
    `export const CARTAS_LOCAIS: ReadonlySet<number> = new Set([\n` +
    emDisco.map((id) => `  ${id},`).join('\n') +
    `\n])\n`,
)

const kb = (bytes / 1024).toFixed(0)
console.log(
  `\n${baixadas} baixada(s) (${kb} kB), ${pulos} ja estava(m) em disco, ` +
    `${emDisco.length} no manifesto.`,
)
if (falhas.length) {
  console.error(`\n${falhas.length} falha(s):\n  ${falhas.join('\n  ')}`)
  process.exit(1)
}
