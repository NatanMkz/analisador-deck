//! Gerador pseudoaleatorio proprio (xoshiro256++).
//!
//! Implementado aqui de proposito, em vez de usar a crate `rand`: o nucleo
//! compila para WASM, onde `getrandom` exige configuracao extra, e um PRNG
//! semeado explicitamente torna toda simulacao reproduzivel nos testes.
//!
//! Nao e criptograficamente seguro, e nao precisa ser.

/// xoshiro256++ — rapido, periodo de 2^256-1, qualidade estatistica excelente.
#[derive(Debug, Clone)]
pub struct Rng {
    state: [u64; 4],
}

impl Rng {
    /// Cria um gerador a partir de uma semente.
    ///
    /// A semente passa por SplitMix64 para espalhar os bits: semear xoshiro
    /// com um valor de entropia baixa (como `1`) degrada os primeiros valores.
    pub fn seed_from_u64(seed: u64) -> Self {
        let mut z = seed;
        let mut next = || {
            z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^ (x >> 31)
        };
        Self {
            state: [next(), next(), next(), next()],
        }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let result = self.state[0]
            .wrapping_add(self.state[3])
            .rotate_left(23)
            .wrapping_add(self.state[0]);
        let t = self.state[1] << 17;
        self.state[2] ^= self.state[0];
        self.state[3] ^= self.state[1];
        self.state[1] ^= self.state[2];
        self.state[0] ^= self.state[3];
        self.state[2] ^= t;
        self.state[3] = self.state[3].rotate_left(45);
        result
    }

    /// Inteiro uniforme em `[0, bound)`, sem o vies do operador `%`.
    ///
    /// Usa o metodo de Lemire: multiplica para 128 bits e so recorre ao
    /// descarte quando o resultado cai na faixa que enviesaria.
    #[inline]
    pub fn below(&mut self, bound: u64) -> u64 {
        debug_assert!(bound > 0, "bound precisa ser positivo");
        let mut x = self.next_u64();
        let mut m = (x as u128) * (bound as u128);
        let mut low = m as u64;
        if low < bound {
            let threshold = bound.wrapping_neg() % bound;
            while low < threshold {
                x = self.next_u64();
                m = (x as u128) * (bound as u128);
                low = m as u64;
            }
        }
        (m >> 64) as u64
    }

    /// Embaralha apenas as `k` primeiras posicoes de `slice`.
    ///
    /// E um Fisher-Yates parcial: para comprar 5 cartas de 40 nao ha motivo
    /// para embaralhar as 40. Depois da chamada, `slice[..k]` e uma amostra
    /// uniforme sem reposicao.
    pub fn partial_shuffle<T>(&mut self, slice: &mut [T], k: usize) {
        let len = slice.len();
        let k = k.min(len);
        for i in 0..k {
            let j = i + self.below((len - i) as u64) as usize;
            slice.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesma_semente_gera_mesma_sequencia() {
        let a: Vec<u64> = (0..10).map(|_| Rng::seed_from_u64(42).next_u64()).collect();
        let b: Vec<u64> = (0..10).map(|_| Rng::seed_from_u64(42).next_u64()).collect();
        assert_eq!(a, b);
    }

    #[test]
    fn sementes_diferentes_divergem() {
        let mut a = Rng::seed_from_u64(1);
        let mut b = Rng::seed_from_u64(2);
        assert_ne!(a.next_u64(), b.next_u64());
    }

    #[test]
    fn semente_de_baixa_entropia_nao_trava_em_zero() {
        // Sem o SplitMix64, semear com 0 produziria estado todo-zero.
        let mut rng = Rng::seed_from_u64(0);
        let vals: Vec<u64> = (0..5).map(|_| rng.next_u64()).collect();
        assert!(vals.iter().any(|&v| v != 0));
    }

    #[test]
    fn below_respeita_o_limite() {
        let mut rng = Rng::seed_from_u64(7);
        for _ in 0..10_000 {
            assert!(rng.below(40) < 40);
        }
    }

    #[test]
    fn below_distribui_de_forma_aproximadamente_uniforme() {
        let mut rng = Rng::seed_from_u64(99);
        let mut buckets = [0usize; 10];
        let n = 200_000;
        for _ in 0..n {
            buckets[rng.below(10) as usize] += 1;
        }
        let esperado = n as f64 / 10.0;
        for (i, &c) in buckets.iter().enumerate() {
            let desvio = (c as f64 - esperado).abs() / esperado;
            assert!(desvio < 0.05, "bucket {i} desviou {desvio:.3}");
        }
    }

    #[test]
    fn partial_shuffle_preserva_o_multiset() {
        let mut rng = Rng::seed_from_u64(3);
        let mut v: Vec<u32> = (0..40).collect();
        rng.partial_shuffle(&mut v, 5);
        let mut ordenado = v.clone();
        ordenado.sort_unstable();
        assert_eq!(ordenado, (0..40).collect::<Vec<_>>());
    }

    #[test]
    fn partial_shuffle_aceita_k_maior_que_o_slice() {
        let mut rng = Rng::seed_from_u64(5);
        let mut v = vec![1, 2, 3];
        rng.partial_shuffle(&mut v, 99);
        v.sort_unstable();
        assert_eq!(v, vec![1, 2, 3]);
    }
}
