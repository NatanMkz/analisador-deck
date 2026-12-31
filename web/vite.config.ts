import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'
import wasm from 'vite-plugin-wasm'
import tailwindcss from '@tailwindcss/vite'

export default defineConfig({
  // `wasm` e necessario porque o pacote do wasm-pack importa um .wasm direto.
  // O companheiro usual, `vite-plugin-top-level-await`, foi deixado de fora de
  // proposito: ele exige `rollup`, que o Vite 8 nao expoe mais (usa Rolldown),
  // e com `target: esnext` o top-level await ja e nativo.
  plugins: [svelte(), wasm(), tailwindcss()],

  // O site e estatico: toda a analise roda no browser via WASM, entao nao ha
  // backend nem proxy de API para configurar.
  base: './',

  build: {
    target: 'esnext', // o bundle WASM e o top-level await dependem disso
  },

  worker: {
    format: 'es',
    plugins: () => [wasm()],
  },
})
