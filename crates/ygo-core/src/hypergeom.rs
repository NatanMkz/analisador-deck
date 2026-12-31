//! Distribuicao hipergeometrica: a matematica de comprar sem reposicao.
//!
//! E o modelo exato para "qual a chance de eu abrir com pelo menos N copias
//! de X". Para condicoes compostas, que nao tem forma fechada simples, use
//! [`crate::simulation`].
//!
//! Decks tem no maximo 60 cartas, entao os binomiais cabem em `f64` sem perda
//! relevante; o produto iterativo abaixo evita o overflow que um fatorial direto
//! causaria.

use crate::error::{CoreError, Result};

/// Coeficiente binomial C(n, k) em ponto flutuante.
///
/// Calculado como produto incremental para manter os valores intermediarios
/// pequenos: C(n,k) = prod_{i=1..k} (n-k+i)/i.
pub fn binomial(n: usize, k: usize) -> f64 {
    if k > n {
        return 0.0;
    }
    // C(n,k) == C(n,n-k); usar o menor reduz iteracoes e erro acumulado.
    let k = k.min(n - k);
    let mut acc = 1.0_f64;
    for i in 1..=k {
        acc = acc * ((n - k + i) as f64) / (i as f64);
    }
    acc
}

/// Parametros de uma compra: populacao, sucessos disponiveis e cartas compradas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Draw {
    /// Tamanho do deck.
    pub population: usize,
    /// Quantas copias do que voce quer existem no deck.
    pub successes: usize,
    /// Quantas cartas voce compra.
    pub draws: usize,
}

impl Draw {
    pub fn new(population: usize, successes: usize, draws: usize) -> Result<Self> {
        if draws > population {
            return Err(CoreError::DrawsExceedPopulation { draws, population });
        }
        Ok(Self {
            population,
            // Nao da para ter mais sucessos do que cartas.
            successes: successes.min(population),
            draws,
        })
    }

    /// P(X = k): a chance de comprar exatamente `k` copias.
    pub fn exactly(&self, k: usize) -> f64 {
        if k > self.successes || k > self.draws {
            return 0.0;
        }
        let failures = self.population - self.successes;
        let rest = self.draws - k;
        if rest > failures {
            return 0.0;
        }
        let total = binomial(self.population, self.draws);
        if total == 0.0 {
            return 0.0;
        }
        binomial(self.successes, k) * binomial(failures, rest) / total
    }

    /// P(X >= k). O caso mais util: "abro com pelo menos uma copia?".
    pub fn at_least(&self, k: usize) -> f64 {
        if k == 0 {
            return 1.0;
        }
        let top = self.successes.min(self.draws);
        if k > top {
            return 0.0;
        }
        // Somar a cauda menor reduz o erro de arredondamento acumulado.
        if k <= top / 2 {
            1.0 - (0..k).map(|i| self.exactly(i)).sum::<f64>()
        } else {
            (k..=top).map(|i| self.exactly(i)).sum()
        }
    }

    /// P(X <= k).
    pub fn at_most(&self, k: usize) -> f64 {
        1.0 - self.at_least(k + 1)
    }

    /// Numero esperado de copias na mao: `draws * successes / population`.
    pub fn expected(&self) -> f64 {
        if self.population == 0 {
            return 0.0;
        }
        self.draws as f64 * self.successes as f64 / self.population as f64
    }
}

/// Atalho para a pergunta mais comum: chance de ver ao menos uma copia.
pub fn chance_of_opening(population: usize, successes: usize, draws: usize) -> Result<f64> {
    Ok(Draw::new(population, successes, draws)?.at_least(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tolerancia generosa o suficiente para ruido de f64, estreita o bastante
    /// para pegar erro de formula.
    const EPS: f64 = 1e-9;

    #[test]
    fn binomial_casos_conhecidos() {
        assert_eq!(binomial(5, 0), 1.0);
        assert_eq!(binomial(5, 5), 1.0);
        assert_eq!(binomial(5, 6), 0.0);
        assert!((binomial(40, 5) - 658_008.0).abs() < 1e-3);
        assert!((binomial(37, 5) - 435_897.0).abs() < 1e-3);
    }

    #[test]
    fn binomial_simetrico() {
        for k in 0..=20 {
            assert!((binomial(20, k) - binomial(20, 20 - k)).abs() < 1e-6);
        }
    }

    #[test]
    fn tres_copias_em_quarenta_cartas_abrindo_cinco() {
        // Valor de referencia conhecido no jogo: ~33.76%.
        // Referencia exata: 1 - C(37,5)/C(40,5), com binomiais conferidos a mao.
        let esperado = 1.0 - 435_897.0 / 658_008.0;
        let p = chance_of_opening(40, 3, 5).unwrap();
        assert!(
            (p - esperado).abs() < 1e-12,
            "obtido {p}, esperado {esperado}"
        );
    }

    #[test]
    fn tres_copias_em_quarenta_cartas_abrindo_seis() {
        // Jogando por segundo voce compra 6: ~39.43%.
        // Referencia exata: 1 - C(37,6)/C(40,6).
        let esperado = 1.0 - 2_324_784.0 / 3_838_380.0;
        let p = chance_of_opening(40, 3, 6).unwrap();
        assert!(
            (p - esperado).abs() < 1e-12,
            "obtido {p}, esperado {esperado}"
        );
    }

    #[test]
    fn distribuicao_soma_um() {
        let d = Draw::new(40, 9, 5).unwrap();
        let soma: f64 = (0..=5).map(|k| d.exactly(k)).sum();
        assert!((soma - 1.0).abs() < EPS, "soma {soma}");
    }

    #[test]
    fn at_least_zero_e_certeza() {
        assert_eq!(Draw::new(40, 3, 5).unwrap().at_least(0), 1.0);
    }

    #[test]
    fn at_least_acima_do_disponivel_e_impossivel() {
        assert_eq!(Draw::new(40, 3, 5).unwrap().at_least(4), 0.0);
    }

    #[test]
    fn at_most_complementa_at_least() {
        let d = Draw::new(40, 6, 5).unwrap();
        for k in 0..=5 {
            assert!((d.at_most(k) + d.at_least(k + 1) - 1.0).abs() < EPS);
        }
    }

    #[test]
    fn deck_inteiro_de_sucessos_sempre_abre() {
        assert!((Draw::new(40, 40, 5).unwrap().at_least(5) - 1.0).abs() < EPS);
    }

    #[test]
    fn sem_copias_nunca_abre() {
        assert_eq!(Draw::new(40, 0, 5).unwrap().at_least(1), 0.0);
    }

    #[test]
    fn esperanca_bate_com_a_formula() {
        let d = Draw::new(40, 8, 5).unwrap();
        assert!((d.expected() - 1.0).abs() < EPS);
        // A esperanca tambem e a soma de k * P(X=k).
        let soma: f64 = (0..=5).map(|k| k as f64 * d.exactly(k)).sum();
        assert!((d.expected() - soma).abs() < EPS);
    }

    #[test]
    fn comprar_mais_que_o_deck_e_erro() {
        assert_eq!(
            Draw::new(40, 3, 41).unwrap_err(),
            CoreError::DrawsExceedPopulation {
                draws: 41,
                population: 40
            }
        );
    }
}
