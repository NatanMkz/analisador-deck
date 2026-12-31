import type { Role } from '../../pkg/ygo_wasm'

/** Ordem de exibicao: do mais decisivo para o mais neutro. */
export const ROLES: Role[] = [
  'starter',
  'extender',
  'handtrap',
  'boardbreaker',
  'consistency',
  'interaction',
  'garnet',
  'filler',
]

export const ROLE_LABEL: Record<Role, string> = {
  starter: 'Starter',
  extender: 'Extender',
  handtrap: 'Handtrap',
  boardbreaker: 'Board breaker',
  consistency: 'Consistência',
  interaction: 'Interação',
  garnet: 'Garnet',
  filler: 'Filler',
}

/**
 * Cor por papel, centralizada aqui de proposito: grafico, tabela e grafo usam
 * exatamente a mesma, e e isso que faz o olho associar sem ler legenda.
 */
export const ROLE_COLOR: Record<Role, string> = {
  starter: '#3fb950',
  extender: '#58a6ff',
  handtrap: '#bc8cff',
  boardbreaker: '#f0883e',
  consistency: '#2dd4bf',
  interaction: '#e3b341',
  garnet: '#f85149',
  filler: '#6e7681',
}

export function pct(p: number): string {
  return `${(p * 100).toFixed(1)}%`
}
