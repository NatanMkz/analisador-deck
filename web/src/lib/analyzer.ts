/**
 * Acesso tipado ao worker de analise.
 *
 * Os tipos vem do pacote gerado pelo wasm-pack, que por sua vez sai dos structs
 * Rust via tsify. Ou seja: nenhuma interface e mantida em duas linguagens, e
 * mudar um campo no Rust quebra o TypeScript na compilacao, nao em producao.
 */

import * as Comlink from 'comlink'
import type { AnalyzerApi } from './worker'

const worker = new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' })

export const analyzer = Comlink.wrap<AnalyzerApi>(worker)
