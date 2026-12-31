//! Sinergia medida, nao adivinhada: quais cartas aparecem juntas mais do que
//! o acaso explicaria, num corpus de decks reais.
//!
//! O resto do projeto infere sinergia lendo o texto da carta. Isso acerta o
//! que esta escrito ("busca um monstro Blue-Eyes") e e cego para o que nao
//! esta: duas cartas que todo mundo joga junto porque funciona, sem que
//! nenhuma mencione a outra. Este modulo mede exatamente isso.
//!
//! # O numero e a duvida
//!
//! `lift` diz o tamanho do efeito: 3,0 significa que o par aparece junto tres
//! vezes mais do que apareceria se as escolhas fossem independentes. Sozinho
//! ele mente para cartas raras — duas cartas que aparecem em dois decks, os
//! mesmos dois, dao lift enorme e nao provam nada.
//!
//! Por isso cada par tambem leva um p-valor pelo teste exato de Fisher. Com
//! as margens fixas, o numero de decks que tem as duas cartas segue uma
//! hipergeometrica, que e a mesma distribuicao que o resto do projeto usa
//! para "qual a chance de abrir com esta carta". Aqui a populacao e o corpus,
//! os sucessos sao os decks que tem A e as compras sao os decks que tem B.
//!
//! # Por que ha correcao de multiplos testes
//!
//! Um corpus de 300 cartas gera ~45 mil pares. A 5%, o acaso sozinho entrega
//! cerca de 2 250 pares "significativos". Sem corrigir, a lista de sinergias
//! seria majoritariamente ruido com cara de descoberta. O `q_value` e o
//! p-valor ajustado por Benjamini-Hochberg: filtrar por `q <= 0,05` mantem a
//! proporcao esperada de falsos positivos entre os aprovados em 5%.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::card::CardId;
use crate::deck::Deck;

/// Decks reduzidos ao que importa aqui: quais cartas estao presentes.
///
/// Quantidade e descartada de proposito. A pergunta e "estas duas andam
/// juntas?", e um deck com tres copias de uma carta nao e tres evidencias de
/// nada — e um deck.
#[derive(Debug, Clone, Default)]
pub struct Corpus {
    decks: Vec<BTreeSet<CardId>>,
}

impl Corpus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Acrescenta um deck: main e extra juntos, side de fora.
    ///
    /// O extra entra porque e sinal forte — um Link na lista implica os
    /// materiais que o invocam, e essa e justamente a ligacao que o texto da
    /// carta as vezes nao revela. O side fica fora porque responde a outra
    /// pergunta: ele e escolhido contra o campo do torneio, nao pelo que
    /// combina com o deck, e misturar as duas coisas inventaria pares.
    pub fn add(&mut self, deck: &Deck) {
        let presentes: BTreeSet<CardId> =
            deck.main.iter().chain(deck.extra.iter()).copied().collect();
        if !presentes.is_empty() {
            self.decks.push(presentes);
        }
    }

    pub fn from_decks<'a>(decks: impl IntoIterator<Item = &'a Deck>) -> Self {
        let mut c = Self::new();
        for d in decks {
            c.add(d);
        }
        c
    }

    pub fn len(&self) -> usize {
        self.decks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.decks.is_empty()
    }

    /// Em quantos decks cada carta aparece.
    pub fn contagens(&self) -> BTreeMap<CardId, usize> {
        let mut m = BTreeMap::new();
        for d in &self.decks {
            for &id in d {
                *m.entry(id).or_insert(0) += 1;
            }
        }
        m
    }
}

/// O que se exige de um par para ele aparecer no resultado.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynergyConfig {
    /// Carta que aparece em menos decks que isto nem entra na conta. Corta o
    /// grosso do ruido antes do teste, e reduz o numero de testes, o que
    /// deixa a correcao de multiplos testes menos severa com quem sobra.
    pub min_decks_per_card: usize,
    /// Quantos decks precisam ter as duas cartas.
    pub min_decks_per_pair: usize,
    /// Teto de falsos positivos aceito entre os pares aprovados.
    pub max_q: f64,
    /// Lift minimo. Um par pode ser muito significativo e irrelevante: com
    /// corpus grande, lift 1,05 passa no teste sem dizer nada util.
    pub min_lift: f64,
    /// Quantos pares devolver, dos mais fortes para baixo.
    pub max_pairs: usize,
}

impl Default for SynergyConfig {
    fn default() -> Self {
        Self {
            min_decks_per_card: 3,
            min_decks_per_pair: 3,
            max_q: 0.05,
            min_lift: 1.5,
            max_pairs: 50,
        }
    }
}

/// Um par de cartas e o quanto se pode dizer sobre ele.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PairStat {
    pub a: CardId,
    pub b: CardId,
    /// Decks com a carta `a`.
    pub decks_a: usize,
    /// Decks com a carta `b`.
    pub decks_b: usize,
    /// Decks com as duas.
    pub decks_both: usize,
    /// Quantos decks teriam as duas se as escolhas fossem independentes.
    pub expected_both: f64,
    /// `decks_both / expected_both`.
    pub lift: f64,
    /// Teste exato de Fisher, cauda superior.
    pub p_value: f64,
    /// `p_value` ajustado por Benjamini-Hochberg.
    pub q_value: f64,
}

/// Por que a lista saiu do tamanho que saiu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Veredito {
    /// Ha pares que passam em tudo.
    Encontrou,
    /// Nenhum par passou, e o corpus e grande o bastante para isso significar
    /// alguma coisa: as cartas destes decks nao se agrupam.
    NadaAcimaDoAcaso,
    /// Nenhum par passou, mas com este corpus nem um par perfeito passaria.
    /// A resposta nao e "nao ha sinergia", e "nao da para saber daqui".
    CorpusPequenoDemais,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SynergyReport {
    pub corpus_size: usize,
    /// Cartas que passaram em `min_decks_per_card`.
    pub cards_considered: usize,
    /// Pares efetivamente testados; e o `m` da correcao.
    pub pairs_tested: usize,
    /// O menor q-valor que um par poderia alcancar neste corpus, ainda que
    /// aparecesse junto em todas as oportunidades. Acima de `max_q`, nenhuma
    /// evidencia e obtivel e so o tamanho do corpus resolve.
    pub best_possible_q: f64,
    pub veredito: Veredito,
    pub pairs: Vec<PairStat>,
}

impl SynergyReport {
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
}

/// Logaritmo dos fatoriais ate `n`, para tirar a hipergeometrica do espaco
/// linear.
///
/// `hypergeom::binomial` trabalha em f64 direto e passa de 1e308 por volta de
/// mil decks, virando infinito e depois NaN. Mil arquivos .ydk numa pasta nao
/// e cenario exotico, e um NaN aqui nao apareceria como erro: apareceria como
/// par ausente da lista.
fn ln_fatoriais(n: usize) -> Vec<f64> {
    let mut v = Vec::with_capacity(n + 1);
    let mut acc = 0.0;
    v.push(0.0);
    for i in 1..=n {
        acc += (i as f64).ln();
        v.push(acc);
    }
    v
}

/// P(X >= k) para X ~ Hipergeometrica(n, sucessos, compras).
///
/// Soma a cauda em espaco log e so entao exponencia cada termo.
fn cauda_superior(lf: &[f64], n: usize, sucessos: usize, compras: usize, k: usize) -> f64 {
    let ln_c = |a: usize, b: usize| -> f64 {
        if b > a {
            f64::NEG_INFINITY
        } else {
            lf[a] - lf[b] - lf[a - b]
        }
    };
    let total = ln_c(n, compras);
    let teto = sucessos.min(compras);
    let piso = compras.saturating_sub(n - sucessos);
    if k <= piso {
        return 1.0;
    }
    let soma: f64 = (k..=teto)
        .map(|i| (ln_c(sucessos, i) + ln_c(n - sucessos, compras - i) - total).exp())
        .sum();
    soma.clamp(0.0, 1.0)
}

/// Benjamini-Hochberg sobre p-valores ja ordenados de forma crescente.
///
/// `m` e o tamanho da familia de hipoteses, que nao e necessariamente o
/// tamanho de `ps_ordenados`: pares que nunca coexistem tem p = 1 exato e
/// jamais afetam o corte, entao nao precisam ser calculados — mas precisam
/// ser contados, senao a correcao e feita sobre uma amostra escolhida a
/// dedo e deixa de corrigir qualquer coisa.
///
/// Percorre de tras para frente impondo monotonicidade: sem isso um par com
/// p menor poderia receber q maior que o do par seguinte, o que tornaria o
/// corte por q incoerente com a ordem da lista.
fn bh(ps_ordenados: &[f64], m: usize) -> Vec<f64> {
    debug_assert!(m >= ps_ordenados.len(), "familia menor que a amostra");
    let len = ps_ordenados.len();
    let mut q = vec![0.0; len];
    // Comeca em 1,0 porque e esse o q dos pares omitidos: eles tem p = 1, e
    // 1 * m/j >= 1 para todo j <= m. Omiti-los nao muda o resultado.
    let mut menor = 1.0_f64;
    for i in (0..len).rev() {
        let bruto = ps_ordenados[i] * m as f64 / (i + 1) as f64;
        menor = menor.min(bruto).min(1.0);
        q[i] = menor;
    }
    q
}

/// Um par medido, reduzido ao que o grafo precisa saber.
///
/// Simetrico de proposito: `a` e sempre o menor passcode. Co-ocorrencia nao
/// tem direcao, e guardar `(a,b)` e `(b,a)` como coisas distintas abriria a
/// porta para o site desenhar uma seta onde nao ha nenhuma.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeasuredLink {
    pub a: CardId,
    pub b: CardId,
    pub lift: f64,
    pub q_value: f64,
    pub decks_both: usize,
}

/// A tabela que o CLI exporta e o site consome.
///
/// Carrega a procedencia junto com os numeros. Sem `corpus_size` e
/// `corpus_label`, uma tabela de 8 decks e uma de 8 000 ficam
/// indistinguiveis na tela, e a primeira nao deveria convencer ninguem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SynergyTable {
    /// Versao do formato. O site recusa o que nao entende em vez de adivinhar.
    pub version: u32,
    /// Quantos decks foram medidos.
    pub corpus_size: usize,
    /// Como a pessoa chamou o corpus, para aparecer na tela.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corpus_label: Option<String>,
    pub cards_considered: usize,
    pub pairs_tested: usize,
    pub max_q: f64,
    pub min_lift: f64,
    pub pairs: Vec<MeasuredLink>,
}

/// Versao de formato corrente.
pub const TABLE_VERSION: u32 = 1;

impl SynergyTable {
    pub fn from_report(r: &SynergyReport, cfg: &SynergyConfig, label: Option<String>) -> Self {
        Self {
            version: TABLE_VERSION,
            corpus_size: r.corpus_size,
            corpus_label: label,
            cards_considered: r.cards_considered,
            pairs_tested: r.pairs_tested,
            max_q: cfg.max_q,
            min_lift: cfg.min_lift,
            pairs: r
                .pairs
                .iter()
                .map(|p| MeasuredLink {
                    a: p.a.min(p.b),
                    b: p.a.max(p.b),
                    lift: p.lift,
                    q_value: p.q_value,
                    decks_both: p.decks_both,
                })
                .collect(),
        }
    }

    /// Os pares em que as duas cartas estao no conjunto dado.
    ///
    /// Uma tabela medida num corpus grande fala de milhares de cartas; o
    /// deck na tela tem algumas dezenas. Filtrar aqui evita que o grafo
    /// receba pares que nao tem onde ser desenhados.
    pub fn restrito_a(&self, presentes: &BTreeSet<CardId>) -> Vec<MeasuredLink> {
        self.pairs
            .iter()
            .filter(|p| presentes.contains(&p.a) && presentes.contains(&p.b))
            .copied()
            .collect()
    }
}

/// Quantos decks seriam precisos para que *algum* par pudesse alcancar
/// `max_q`, com `cartas` cartas em jogo.
///
/// Serve para transformar "o corpus e pequeno demais" num numero acionavel.
/// E uma estimativa otimista por dois motivos: supoe o par mais extremo
/// possivel, que os dados reais raramente entregam, e mantem `cartas` fixo,
/// embora um corpus maior traga cartas novas e aumente a familia de testes.
/// Ou seja, e um piso — abaixo disto e certo que nada aparece.
pub fn decks_necessarios(cartas: usize, max_q: f64) -> usize {
    if cartas < 2 || !(0.0..=1.0).contains(&max_q) || max_q <= 0.0 {
        return usize::MAX;
    }
    let m = (cartas * (cartas - 1) / 2) as f64;
    let alvo = max_q / m;
    // p_minimo(n) = 1/C(n, n/2) cai mais rapido que qualquer corpus plausivel
    // precisaria; 4 096 e teto de seguranca, nao um limite real.
    let mut lf = vec![0.0f64];
    let mut acc = 0.0;
    for n in 1..=4_096usize {
        acc += (n as f64).ln();
        lf.push(acc);
        let meio = n / 2;
        if (lf[meio] + lf[n - meio] - lf[n]).exp() <= alvo {
            return n;
        }
    }
    usize::MAX
}

/// Mede a sinergia entre pares de cartas do corpus.
pub fn mine(corpus: &Corpus, config: &SynergyConfig) -> SynergyReport {
    let n = corpus.len();
    let contagens = corpus.contagens();

    let frequentes: Vec<CardId> = contagens
        .iter()
        .filter(|(_, c)| **c >= config.min_decks_per_card)
        .map(|(&id, _)| id)
        .collect();

    let vazio = SynergyReport {
        corpus_size: n,
        cards_considered: frequentes.len(),
        pairs_tested: 0,
        best_possible_q: 1.0,
        veredito: Veredito::CorpusPequenoDemais,
        pairs: Vec::new(),
    };
    if n < 2 || frequentes.len() < 2 {
        return vazio;
    }

    let lf = ln_fatoriais(n);
    let indice: BTreeMap<CardId, usize> = frequentes
        .iter()
        .enumerate()
        .map(|(i, &c)| (c, i))
        .collect();

    // Conta os pares percorrendo cada deck, e nao todos os pares possiveis:
    // um deck contribui com C(k,2) pares, e so os pares que existem em algum
    // deck podem ter decks_both > 0.
    let mut juntos: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for deck in &corpus.decks {
        let mut ids: Vec<usize> = deck.iter().filter_map(|c| indice.get(c).copied()).collect();
        ids.sort_unstable();
        for i in 0..ids.len() {
            for j in (i + 1)..ids.len() {
                *juntos.entry((ids[i], ids[j])).or_insert(0) += 1;
            }
        }
    }

    // Todo par que coexiste ao menos uma vez e uma hipotese testada. Os
    // cortes por min_decks_per_pair e min_lift sao de exibicao e entram
    // depois da correcao — aplica-los antes seria escolher os casos mais
    // extremos e so entao perguntar se sao extremos.
    let mut brutos: Vec<PairStat> = Vec::new();
    for (&(i, j), &ambos) in &juntos {
        let (a, b) = (frequentes[i], frequentes[j]);
        let na = contagens[&a];
        let nb = contagens[&b];
        let esperado = na as f64 * nb as f64 / n as f64;
        let lift = if esperado > 0.0 {
            ambos as f64 / esperado
        } else {
            0.0
        };
        brutos.push(PairStat {
            a,
            b,
            decks_a: na,
            decks_b: nb,
            decks_both: ambos,
            expected_both: esperado,
            lift,
            p_value: cauda_superior(&lf, n, na, nb, ambos),
            q_value: 1.0,
        });
    }

    // A familia e todo par possivel entre as cartas consideradas, inclusive
    // os que nunca coexistem. Com 60 cartas sao 1 770 hipoteses; corrigir
    // por 20 em vez de 1 770 deixa passar dezenas de pares de puro acaso.
    let k = frequentes.len();
    let m = k * (k - 1) / 2;
    if brutos.is_empty() {
        return SynergyReport {
            pairs_tested: m,
            ..vazio
        };
    }

    brutos.sort_by(|x, y| {
        x.p_value
            .partial_cmp(&y.p_value)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                y.lift
                    .partial_cmp(&x.lift)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(x.a.cmp(&y.a))
            .then(x.b.cmp(&y.b))
    });
    let ps: Vec<f64> = brutos.iter().map(|p| p.p_value).collect();
    for (p, q) in brutos.iter_mut().zip(bh(&ps, m)) {
        p.q_value = q;
    }

    // Teto de evidencia deste corpus, antes de olhar para os dados: duas
    // cartas em metade dos decks cada, sempre as mesmas. Dai p = 1/C(n, n/2),
    // o menor p-valor que um par pode ter com `n` decks.
    //
    // Metade, e nao a carta mais frequente: uma carta presente em todos os
    // decks e independente de tudo por construcao, e daria p = 1. Usa-la
    // aqui faria o teto dizer "corpus pequeno" para qualquer corpus que
    // tivesse uma staple.
    // p = 1 / C(n, n/2), em log para nao estourar.
    let meio = n / 2;
    let p_minimo = (lf[meio] + lf[n - meio] - lf[n]).exp();
    let best_possible_q = (p_minimo * m as f64).min(1.0);

    let aprovados: Vec<PairStat> = brutos
        .iter()
        .filter(|p| {
            p.q_value <= config.max_q
                && p.decks_both >= config.min_decks_per_pair
                && p.lift >= config.min_lift
        })
        .take(config.max_pairs)
        .copied()
        .collect();

    let veredito = if !aprovados.is_empty() {
        Veredito::Encontrou
    } else if best_possible_q > config.max_q {
        Veredito::CorpusPequenoDemais
    } else {
        Veredito::NadaAcimaDoAcaso
    };

    SynergyReport {
        corpus_size: n,
        cards_considered: frequentes.len(),
        pairs_tested: m,
        best_possible_q,
        veredito,
        pairs: aprovados,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hypergeom::Draw;

    fn deck(main: &[CardId], extra: &[CardId], side: &[CardId]) -> Deck {
        Deck {
            main: main.to_vec(),
            extra: extra.to_vec(),
            side: side.to_vec(),
        }
    }

    fn corpus(listas: &[&[CardId]]) -> Corpus {
        let decks: Vec<Deck> = listas.iter().map(|l| deck(l, &[], &[])).collect();
        Corpus::from_decks(decks.iter())
    }

    /// A cauda em log tem de concordar com a hipergeometrica ja testada do
    /// projeto. Enquanto `Draw` aguenta os numeros, as duas sao a mesma
    /// conta por caminhos diferentes; se divergirem, uma delas esta errada.
    #[test]
    fn cauda_bate_com_a_hipergeometrica_existente() {
        for n in [2usize, 5, 17, 40, 99] {
            let lf = ln_fatoriais(n);
            for sucessos in 0..=n {
                for compras in 0..=n {
                    for k in 0..=sucessos.min(compras) {
                        let meu = cauda_superior(&lf, n, sucessos, compras, k);
                        let dele = Draw::new(n, sucessos, compras).unwrap().at_least(k);
                        assert!(
                            (meu - dele).abs() < 1e-9,
                            "n={n} s={sucessos} c={compras} k={k}: {meu} vs {dele}"
                        );
                    }
                }
            }
        }
    }

    /// O caso que motivou o espaco log: aqui `binomial` ja e infinito.
    #[test]
    fn cauda_sobrevive_a_corpus_que_estoura_f64() {
        let n = 5_000;
        let lf = ln_fatoriais(n);
        let p = cauda_superior(&lf, n, 2_500, 2_500, 2_000);
        assert!(p.is_finite(), "virou {p}");
        assert!((0.0..=1.0).contains(&p), "fora de [0,1]: {p}");
        // 2000 de 2500 e muito acima dos 1250 esperados: tem de ser raro.
        assert!(p < 1e-100, "deveria ser minusculo, veio {p}");
        // E a conta antiga de fato quebra aqui, que e a razao de existir esta.
        assert!(crate::hypergeom::binomial(n, n / 2).is_infinite());
    }

    #[test]
    fn fisher_confere_com_a_conta_a_mao() {
        // 10 decks, A em 5, B em 5, as duas nos mesmos 5.
        // p = C(5,5)*C(5,0)/C(10,5) = 1/252.
        let lf = ln_fatoriais(10);
        let p = cauda_superior(&lf, 10, 5, 5, 5);
        assert!((p - 1.0 / 252.0).abs() < 1e-12, "veio {p}");
    }

    #[test]
    fn copias_nao_contam_duas_vezes() {
        let mut c = Corpus::new();
        c.add(&deck(&[1, 1, 1, 2, 2, 2], &[], &[]));
        assert_eq!(c.len(), 1);
        assert_eq!(c.contagens()[&1], 1, "tres copias ainda sao um deck");
    }

    #[test]
    fn side_fica_de_fora_e_extra_entra() {
        let mut c = Corpus::new();
        c.add(&deck(&[1], &[2], &[3]));
        let n = c.contagens();
        assert_eq!(n.get(&1), Some(&1));
        assert_eq!(n.get(&2), Some(&1), "extra deveria contar");
        assert_eq!(n.get(&3), None, "side nao deveria contar");
    }

    #[test]
    fn par_que_sempre_anda_junto_aparece() {
        // 20 decks: 10 tem {1,2}, 10 tem {3,4}. Nunca se misturam.
        let mut listas: Vec<&[CardId]> = Vec::new();
        for _ in 0..10 {
            listas.push(&[1, 2]);
        }
        for _ in 0..10 {
            listas.push(&[3, 4]);
        }
        let r = mine(&corpus(&listas), &SynergyConfig::default());
        assert_eq!(r.veredito, Veredito::Encontrou);
        let p: Vec<(CardId, CardId)> = r.pairs.iter().map(|x| (x.a, x.b)).collect();
        assert!(p.contains(&(1, 2)), "faltou (1,2) em {p:?}");
        assert!(p.contains(&(3, 4)), "faltou (3,4) em {p:?}");
        assert!(!p.contains(&(1, 3)), "(1,3) nunca coexistem e apareceu");
        let um_dois = r.pairs.iter().find(|x| (x.a, x.b) == (1, 2)).unwrap();
        assert_eq!(um_dois.decks_both, 10);
        assert!((um_dois.lift - 2.0).abs() < 1e-9, "lift {}", um_dois.lift);
    }

    /// Uma staple nao e sinergia: se esta em todo deck, nao prefere ninguem.
    #[test]
    fn carta_onipresente_nao_vira_sinergia() {
        let mut listas: Vec<&[CardId]> = Vec::new();
        for _ in 0..10 {
            listas.push(&[9, 1, 2]);
        }
        for _ in 0..10 {
            listas.push(&[9, 3, 4]);
        }
        let r = mine(&corpus(&listas), &SynergyConfig::default());
        for par in &r.pairs {
            assert!(par.a != 9 && par.b != 9, "a staple 9 entrou: {par:?}");
        }
    }

    #[test]
    fn corpus_minusculo_admite_que_nao_sabe() {
        // Quatro decks, par perfeito. O efeito e maximo e a evidencia nao da.
        let r = mine(
            &corpus(&[&[1, 2], &[1, 2], &[1, 2], &[3, 4]]),
            &SynergyConfig::default(),
        );
        assert_eq!(r.veredito, Veredito::CorpusPequenoDemais);
        assert!(r.is_empty());
        assert!(r.best_possible_q > 0.05, "teto {}", r.best_possible_q);
    }

    #[test]
    fn bh_nunca_decresce_e_nunca_reduz_o_p() {
        let ps = [0.001, 0.008, 0.02, 0.04, 0.3, 0.7];
        let q = bh(&ps, ps.len());
        for i in 1..q.len() {
            assert!(q[i] >= q[i - 1], "q caiu em {i}: {q:?}");
        }
        for (p, q) in ps.iter().zip(&q) {
            assert!(*q >= p - 1e-12, "q {q} menor que p {p}");
            assert!(*q <= 1.0);
        }
    }

    /// Regressao: a familia e todo par possivel, nao os que sobreviveram ao
    /// filtro. Corrigir pelo tamanho da amostra selecionada nao corrige nada.
    #[test]
    fn familia_maior_que_a_amostra_endurece_o_corte() {
        let ps = [0.001, 0.004];
        let frouxo = bh(&ps, 2);
        let certo = bh(&ps, 1770);
        assert!(frouxo[0] <= 0.05, "com m=2 passaria: {frouxo:?}");
        assert!(certo[0] > 0.05, "com m=1770 nao pode passar: {certo:?}");
        assert_eq!(certo.len(), 2, "devolve um q por p dado, nao por hipotese");
    }

    /// Sem a correcao, 5% de milhares de pares passariam por descoberta.
    #[test]
    fn correcao_segura_ruido_de_corpus_aleatorio() {
        use crate::rng::Rng;
        let mut rng = Rng::seed_from_u64(0x5151);
        let decks: Vec<Deck> = (0..120)
            .map(|_| {
                let mut m = Vec::new();
                for id in 1..=60u32 {
                    // 30% de chance, sem depender de helper de ponto flutuante.
                    if rng.next_u64() % 10 < 3 {
                        m.push(id);
                    }
                }
                deck(&m, &[], &[])
            })
            .collect();
        let r = mine(&Corpus::from_decks(decks.iter()), &SynergyConfig::default());
        assert!(
            r.pairs.is_empty(),
            "decks aleatorios nao tem sinergia; passaram {}: {:?}",
            r.pairs.len(),
            &r.pairs[..r.pairs.len().min(3)]
        );
        assert_eq!(r.veredito, Veredito::NadaAcimaDoAcaso);
        assert!(
            r.pairs_tested > 0,
            "nada foi testado, o teste nao provou nada"
        );
    }

    #[test]
    fn decks_necessarios_cresce_com_a_familia() {
        let poucas = decks_necessarios(10, 0.05);
        let muitas = decks_necessarios(300, 0.05);
        assert!((2..40).contains(&poucas), "veio {poucas}");
        assert!(muitas > poucas, "{muitas} deveria exigir mais que {poucas}");
        assert_eq!(
            decks_necessarios(1, 0.05),
            usize::MAX,
            "sem par, sem resposta"
        );
    }

    /// O numero prometido tem de bater com o veredito de `mine`.
    #[test]
    fn o_piso_prometido_e_mesmo_um_piso() {
        // Abaixo do piso, nem o par perfeito passa.
        let piso = decks_necessarios(2, 0.05);
        let menor = piso - 1;
        let listas: Vec<&[CardId]> = vec![&[1, 2]; menor];
        let r = mine(
            &corpus(&listas),
            &SynergyConfig {
                min_decks_per_card: 1,
                ..Default::default()
            },
        );
        assert!(r.is_empty(), "com {menor} decks nada deveria passar");
        assert_eq!(r.veredito, Veredito::CorpusPequenoDemais);
    }

    #[test]
    fn corpus_vazio_nao_entra_em_panico() {
        let r = mine(&Corpus::new(), &SynergyConfig::default());
        assert_eq!(r.corpus_size, 0);
        assert!(r.is_empty());
    }
}
