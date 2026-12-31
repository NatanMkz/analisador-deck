//! Monte Carlo sobre maos iniciais.
//!
//! A hipergeometrica resolve exatamente "pelo menos N copias de um grupo".
//! Condicoes compostas — conjuncoes, disjuncoes, negacoes sobre varios grupos —
//! nao tem forma fechada pratica, e e para elas que este modulo existe.
//!
//! O resultado e deterministico para uma dada semente, inclusive com
//! `--features parallel`: as iteracoes sao fatiadas em blocos de tamanho fixo
//! e cada bloco deriva a propria semente do indice, de modo que o agendamento
//! de threads nao influencia o resultado.

use crate::card::CardId;
use crate::condition::{Condition, GroupSet};
use crate::error::Result;
use crate::rng::Rng;
use serde::{Deserialize, Serialize};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

/// Quantas maos cada bloco paralelo processa.
///
/// Grande o bastante para o custo de agendamento sumir, pequeno o bastante
/// para equilibrar a carga entre nucleos.
const CHUNK: usize = 8_192;

/// Mao de 5 cartas: quem joga primeiro no TCG.
pub const HAND_GOING_FIRST: usize = 5;
/// Mao de 6 cartas: quem joga por segundo.
pub const HAND_GOING_SECOND: usize = 6;

/// Parametros de uma simulacao.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimulationConfig {
    pub hand_size: usize,
    pub iterations: usize,
    /// Semente fixa deixa o resultado reproduzivel.
    pub seed: u64,
}

impl Default for SimulationConfig {
    fn default() -> Self {
        Self {
            hand_size: HAND_GOING_FIRST,
            iterations: 100_000,
            seed: 0xDEAD_BEEF,
        }
    }
}

impl SimulationConfig {
    pub fn going_first(iterations: usize) -> Self {
        Self {
            hand_size: HAND_GOING_FIRST,
            iterations,
            ..Default::default()
        }
    }

    pub fn going_second(iterations: usize) -> Self {
        Self {
            hand_size: HAND_GOING_SECOND,
            iterations,
            ..Default::default()
        }
    }

    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }
}

/// O que uma simulacao devolve.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SimulationResult {
    pub iterations: usize,
    pub successes: usize,
    /// Proporcao estimada de maos que satisfazem a condicao.
    pub probability: f64,
}

impl SimulationResult {
    /// Meia-largura do intervalo de confianca de 95% (aproximacao normal).
    ///
    /// Serve para dizer ao usuario quanta precisao ele tem: com 100k iteracoes
    /// a margem fica em torno de 0.3 ponto percentual.
    pub fn margin_of_error(&self) -> f64 {
        if self.iterations == 0 {
            return 0.0;
        }
        let p = self.probability;
        1.96 * (p * (1.0 - p) / self.iterations as f64).sqrt()
    }

    /// Intervalo de confianca de 95%, truncado em [0, 1].
    pub fn confidence_interval(&self) -> (f64, f64) {
        let m = self.margin_of_error();
        (
            (self.probability - m).max(0.0),
            (self.probability + m).min(1.0),
        )
    }
}

/// Processa um bloco de iteracoes contra varias condicoes de uma vez.
///
/// Avaliar todas as condicoes na mesma mao e o ponto: embaralhar e caro,
/// avaliar e barato, entao uma passada serve para N perguntas.
fn run_chunk(
    deck: &[CardId],
    groups: &GroupSet,
    conditions: &[Condition],
    hand_size: usize,
    iterations: usize,
    seed: u64,
) -> Vec<usize> {
    let mut rng = Rng::seed_from_u64(seed);
    let mut scratch = deck.to_vec();
    let mut hits = vec![0usize; conditions.len()];

    for _ in 0..iterations {
        rng.partial_shuffle(&mut scratch, hand_size);
        let hand = &scratch[..hand_size];
        for (i, cond) in conditions.iter().enumerate() {
            if cond.eval(hand, groups) {
                hits[i] += 1;
            }
        }
    }
    hits
}

/// Simula varias condicoes em uma unica passada pelo deck.
///
/// Prefira esta funcao a chamar [`simulate`] em laco: o custo dominante e o
/// embaralhamento, que aqui e compartilhado.
pub fn simulate_many(
    deck: &[CardId],
    groups: &GroupSet,
    conditions: &[Condition],
    config: SimulationConfig,
) -> Result<Vec<SimulationResult>> {
    for c in conditions {
        c.validate(groups)?;
    }

    let hand_size = config.hand_size.min(deck.len());

    if conditions.is_empty() || config.iterations == 0 || deck.is_empty() {
        return Ok(conditions
            .iter()
            .map(|_| SimulationResult {
                iterations: config.iterations,
                successes: 0,
                probability: 0.0,
            })
            .collect());
    }

    // Blocos de tamanho fixo, cada um com semente derivada do indice: o
    // resultado nao depende de quantas threads existem nem da ordem delas.
    let n_chunks = config.iterations.div_ceil(CHUNK);
    let chunk_spec: Vec<(usize, u64)> = (0..n_chunks)
        .map(|i| {
            let size = CHUNK.min(config.iterations - i * CHUNK);
            (
                size,
                config
                    .seed
                    .wrapping_add(i as u64)
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15),
            )
        })
        .collect();

    #[cfg(feature = "parallel")]
    let totals = chunk_spec
        .par_iter()
        .map(|&(size, seed)| run_chunk(deck, groups, conditions, hand_size, size, seed))
        .reduce(
            || vec![0usize; conditions.len()],
            |mut a, b| {
                for (x, y) in a.iter_mut().zip(b) {
                    *x += y;
                }
                a
            },
        );

    #[cfg(not(feature = "parallel"))]
    let totals =
        chunk_spec
            .iter()
            .fold(vec![0usize; conditions.len()], |mut acc, &(size, seed)| {
                let hits = run_chunk(deck, groups, conditions, hand_size, size, seed);
                for (x, y) in acc.iter_mut().zip(hits) {
                    *x += y;
                }
                acc
            });

    Ok(totals
        .into_iter()
        .map(|successes| SimulationResult {
            iterations: config.iterations,
            successes,
            probability: successes as f64 / config.iterations as f64,
        })
        .collect())
}

/// Simula uma unica condicao.
pub fn simulate(
    deck: &[CardId],
    groups: &GroupSet,
    condition: &Condition,
    config: SimulationConfig,
) -> Result<SimulationResult> {
    let results = simulate_many(deck, groups, std::slice::from_ref(condition), config)?;
    Ok(results[0])
}

/// Sorteia uma unica mao. Alimenta o simulador visual de mao inicial.
pub fn sample_hand(deck: &[CardId], hand_size: usize, seed: u64) -> Vec<CardId> {
    let mut rng = Rng::seed_from_u64(seed);
    let mut scratch = deck.to_vec();
    let k = hand_size.min(scratch.len());
    rng.partial_shuffle(&mut scratch, k);
    scratch.truncate(k);
    scratch
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hypergeom::chance_of_opening;

    /// Deck de 40 cartas: ids 1..=3 sao starters, o resto e enchimento.
    fn deck40() -> Vec<CardId> {
        let mut d = vec![1, 2, 3];
        d.extend(100..137);
        assert_eq!(d.len(), 40);
        d
    }

    fn grupos() -> GroupSet {
        let mut g = GroupSet::new();
        g.insert("starter", [1, 2, 3]);
        g.insert("brick", [100, 101, 102]);
        g
    }

    #[test]
    fn convergindo_para_a_hipergeometrica() {
        // A prova real do motor: o Monte Carlo tem que reproduzir o valor exato.
        let exato = chance_of_opening(40, 3, 5).unwrap();
        let r = simulate(
            &deck40(),
            &grupos(),
            &Condition::at_least("starter", 1),
            SimulationConfig::going_first(200_000).with_seed(12345),
        )
        .unwrap();

        assert!(
            (r.probability - exato).abs() < 0.005,
            "simulado {:.4} vs exato {:.4}",
            r.probability,
            exato
        );
    }

    #[test]
    fn convergindo_tambem_jogando_por_segundo() {
        let exato = chance_of_opening(40, 3, 6).unwrap();
        let r = simulate(
            &deck40(),
            &grupos(),
            &Condition::at_least("starter", 1),
            SimulationConfig::going_second(200_000).with_seed(999),
        )
        .unwrap();
        assert!((r.probability - exato).abs() < 0.005);
    }

    #[test]
    fn mesma_semente_gera_o_mesmo_resultado() {
        let cfg = SimulationConfig::going_first(50_000).with_seed(7);
        let a = simulate(
            &deck40(),
            &grupos(),
            &Condition::at_least("starter", 1),
            cfg,
        )
        .unwrap();
        let b = simulate(
            &deck40(),
            &grupos(),
            &Condition::at_least("starter", 1),
            cfg,
        )
        .unwrap();
        assert_eq!(a.successes, b.successes);
    }

    #[test]
    fn simulate_many_bate_com_chamadas_individuais() {
        let cfg = SimulationConfig::going_first(20_000).with_seed(55);
        let conds = vec![
            Condition::at_least("starter", 1),
            Condition::at_most("brick", 1),
        ];
        let juntos = simulate_many(&deck40(), &grupos(), &conds, cfg).unwrap();
        for (i, c) in conds.iter().enumerate() {
            let sozinho = simulate(&deck40(), &grupos(), c, cfg).unwrap();
            assert_eq!(juntos[i].successes, sozinho.successes, "condicao {i}");
        }
    }

    #[test]
    fn condicao_sempre_verdadeira_da_cem_por_cento() {
        let r = simulate(
            &deck40(),
            &grupos(),
            &Condition::Always,
            SimulationConfig::going_first(1_000),
        )
        .unwrap();
        assert_eq!(r.probability, 1.0);
    }

    #[test]
    fn condicao_impossivel_da_zero() {
        let r = simulate(
            &deck40(),
            &grupos(),
            &Condition::at_least("starter", 4),
            SimulationConfig::going_first(1_000),
        )
        .unwrap();
        assert_eq!(r.successes, 0);
    }

    #[test]
    fn grupo_desconhecido_falha_antes_de_simular() {
        let err = simulate(
            &deck40(),
            &grupos(),
            &Condition::at_least("nao_existe", 1),
            SimulationConfig::going_first(10),
        )
        .unwrap_err();
        assert!(matches!(err, crate::error::CoreError::UnknownGroup(_)));
    }

    #[test]
    fn margem_de_erro_encolhe_com_mais_iteracoes() {
        let poucas = simulate(
            &deck40(),
            &grupos(),
            &Condition::at_least("starter", 1),
            SimulationConfig::going_first(1_000),
        )
        .unwrap();
        let muitas = simulate(
            &deck40(),
            &grupos(),
            &Condition::at_least("starter", 1),
            SimulationConfig::going_first(100_000),
        )
        .unwrap();
        assert!(muitas.margin_of_error() < poucas.margin_of_error());
    }

    #[test]
    fn intervalo_de_confianca_fica_dentro_de_zero_e_um() {
        let r = SimulationResult {
            iterations: 100,
            successes: 100,
            probability: 1.0,
        };
        let (lo, hi) = r.confidence_interval();
        assert!(lo >= 0.0 && hi <= 1.0);
    }

    #[test]
    fn sample_hand_devolve_o_tamanho_pedido() {
        let h = sample_hand(&deck40(), 5, 42);
        assert_eq!(h.len(), 5);
    }

    #[test]
    fn sample_hand_nao_estoura_em_deck_pequeno() {
        assert_eq!(sample_hand(&[1, 2], 5, 1).len(), 2);
    }

    #[test]
    fn deck_vazio_nao_entra_em_panico() {
        let r = simulate(
            &[],
            &grupos(),
            &Condition::at_least("starter", 1),
            SimulationConfig::going_first(100),
        )
        .unwrap();
        assert_eq!(r.successes, 0);
    }
}
