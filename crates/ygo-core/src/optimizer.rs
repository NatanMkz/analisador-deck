//! Otimizador de proporcoes do deck.
//!
//! Responde a pergunta que todo mundo faz montando lista: "trocar a 3a copia
//! do X pela 2a do Y melhora ou piora, e em quanto?". O espaco de busca e o
//! conjunto de trocas de **uma copia** (`-1 A, +1 B`), que preservam o tamanho
//! do main deck, e a busca e um hill climbing simples sobre esse espaco.
//!
//! ## Metodo
//!
//! O usuario descreve o que quer num [`Objective`]: uma lista de condicoes com
//! peso. Peso positivo premia (maximizar P(abrir com starter)), peso negativo
//! penaliza (minimizar P(abrir com 2+ garnets)). O score de um deck e a soma
//! `peso_i * P_i`, e todas as condicoes sao medidas numa unica chamada a
//! [`simulate_many`] — embaralhar e o custo dominante, avaliar condicao e
//! barato, entao uma passada serve para N perguntas.
//!
//! A busca tem duas fases por passo: **triagem** de todas as trocas vizinhas
//! com poucas iteracoes, e **refino** das melhores candidatas com muitas. Sem
//! isso o custo seria proibitivo: o numero de trocas e quadratico no numero de
//! cartas distintas, e cada avaliacao e um Monte Carlo inteiro.
//!
//! ## Ruido (a parte que importa)
//!
//! Um otimizador que persegue ruido de Monte Carlo e pior do que nenhum. Duas
//! defesas:
//!
//! 1. **Common random numbers**: toda variante e simulada com a *mesma semente*
//!    e com o deck guardado na *mesma ordem* (a troca substitui a carta no
//!    lugar dela, em vez de remover e empilhar no fim). As duas variantes veem
//!    entao as mesmas permutacoes de posicoes, e a diferenca medida vem da
//!    carta trocada, nao de sorteios diferentes.
//! 2. **Margem de erro**: cada delta carrega a propria margem, derivada de
//!    [`SimulationResult::margin_of_error`]. Um delta menor que a margem nao e
//!    reportado como melhoria ([`SwapEvaluation::significant`] fica `false`) e
//!    o hill climbing nao o aplica.
//!
//! A margem do delta usa `sqrt(m_antes^2 + m_depois^2)`, que supoe as duas
//! medidas independentes. Com common random numbers elas sao positivamente
//! correlacionadas e a variancia real da diferenca e *menor*, entao a margem
//! daqui e conservadora: erra para o lado de nao declarar melhoria. E o lado
//! certo de errar.
//!
//! ## Limitacoes conhecidas
//!
//! - Hill climbing acha otimo local, nao global. Trocas que so compensam em
//!   par (tirar duas de A para por duas de B) ficam fora do alcance.
//! - So mexe no main deck. Extra e side entram apenas na contagem do limite de
//!   copias, que a banlist aplica somando as tres zonas.
//! - O objetivo e so o que o usuario escreveu. Nada aqui entende que um deck
//!   precisa de monstros, de alvos de busca ou de uma curva de niveis.
//! - Uma troca que zera um grupo do objetivo e *avaliada e reportada*
//!   ([`SwapEvaluation::emptied_groups`]), nao escondida; o hill climbing e que
//!   se recusa a aplica-la, a menos que
//!   [`OptimizerConfig::allow_emptying_groups`] diga o contrario. A razao de
//!   reportar em vez de filtrar: zerar um grupo costuma ser visivelmente ruim
//!   no proprio score, e o usuario merece ver isso em vez de uma lista
//!   misteriosamente podada.

use crate::card::CardId;
use crate::condition::{Condition, GroupSet};
use crate::db::CardDb;
use crate::deck::{Deck, MAIN_MAX, MAIN_MIN};
use crate::error::{CoreError, Result};
use crate::simulation::{
    HAND_GOING_FIRST, HAND_GOING_SECOND, SimulationConfig, SimulationResult, simulate_many,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

/// Limite de copias assumido para uma carta que nao esta na base.
///
/// Mesmo default de [`crate::card::Card::max_copies`]: sem informacao de
/// banlist, 3 e o teto das regras.
const DEFAULT_MAX_COPIES: usize = 3;

// ---------------------------------------------------------------------------
// Funcao objetivo
// ---------------------------------------------------------------------------

/// Um componente da funcao objetivo: uma condicao e quanto ela vale.
///
/// Peso positivo premia a probabilidade da condicao, negativo penaliza. A
/// magnitude diz quanto um ponto percentual deste termo vale comparado aos
/// outros: `weight: 2.0` faz o termo pesar o dobro.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectiveTerm {
    /// Nome legivel, para o relatorio mostrar "starter" em vez da AST.
    pub label: String,
    pub condition: Condition,
    pub weight: f64,
}

impl ObjectiveTerm {
    /// Termo a maximizar (peso `+1`).
    pub fn maximize(label: impl Into<String>, condition: Condition) -> Self {
        Self {
            label: label.into(),
            condition,
            weight: 1.0,
        }
    }

    /// Termo a minimizar (peso `-1`).
    pub fn minimize(label: impl Into<String>, condition: Condition) -> Self {
        Self {
            label: label.into(),
            condition,
            weight: -1.0,
        }
    }

    /// Termo com peso arbitrario.
    pub fn weighted(label: impl Into<String>, condition: Condition, weight: f64) -> Self {
        Self {
            label: label.into(),
            condition,
            weight,
        }
    }
}

/// A funcao objetivo: combinacao ponderada de condicoes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Objective {
    pub terms: Vec<ObjectiveTerm>,
}

impl Objective {
    pub fn new() -> Self {
        Self::default()
    }

    /// Acrescenta um termo, encadeavel.
    #[must_use]
    pub fn with(mut self, term: ObjectiveTerm) -> Self {
        self.terms.push(term);
        self
    }

    pub fn len(&self) -> usize {
        self.terms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// As condicoes na ordem dos termos, para alimentar [`simulate_many`].
    fn conditions(&self) -> Vec<Condition> {
        self.terms.iter().map(|t| t.condition.clone()).collect()
    }

    /// Soma ponderada das probabilidades.
    fn score(&self, results: &[SimulationResult]) -> f64 {
        self.terms
            .iter()
            .zip(results)
            .map(|(t, r)| t.weight * r.probability)
            .sum()
    }

    fn validate(&self, groups: &GroupSet) -> Result<()> {
        self.terms
            .iter()
            .try_for_each(|t| t.condition.validate(groups))
    }

    /// Todo grupo citado em qualquer termo.
    fn groups_used(&self) -> BTreeSet<String> {
        let mut acc = BTreeSet::new();
        for t in &self.terms {
            collect_groups(&t.condition, &mut acc);
        }
        acc
    }
}

fn collect_groups(cond: &Condition, acc: &mut BTreeSet<String>) {
    match cond {
        Condition::Always => {}
        Condition::Count { group, .. } => {
            acc.insert(group.clone());
        }
        Condition::All(cs) | Condition::Any(cs) => {
            for c in cs {
                collect_groups(c, acc);
            }
        }
        Condition::Not(c) => collect_groups(c, acc),
    }
}

// ---------------------------------------------------------------------------
// Configuracao
// ---------------------------------------------------------------------------

/// Parametros da busca.
///
/// Os defaults miram o uso interativo de um deck de 40: triagem rapida de todas
/// as trocas, refino caro so das finalistas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptimizerConfig {
    pub hand_size: usize,
    /// Iteracoes por variante na fase de triagem.
    pub screen_iterations: usize,
    /// Iteracoes por variante na fase de refino.
    pub refine_iterations: usize,
    /// Quantas finalistas da triagem passam para o refino.
    pub refine_candidates: usize,
    /// Teto de passos do hill climbing.
    pub max_steps: usize,
    /// Semente unica, compartilhada por todas as variantes: e o que faz os
    /// deltas serem comparaveis entre si (common random numbers).
    pub seed: u64,
    /// Se `true`, o hill climbing aceita trocas que zeram um grupo do objetivo.
    pub allow_emptying_groups: bool,
}

impl Default for OptimizerConfig {
    fn default() -> Self {
        Self {
            hand_size: HAND_GOING_FIRST,
            screen_iterations: 20_000,
            refine_iterations: 200_000,
            refine_candidates: 8,
            max_steps: 5,
            seed: 0xDEAD_BEEF,
            allow_emptying_groups: false,
        }
    }
}

impl OptimizerConfig {
    /// Perfil barato, para explorar sem esperar.
    pub fn fast() -> Self {
        Self {
            screen_iterations: 5_000,
            refine_iterations: 50_000,
            refine_candidates: 5,
            ..Default::default()
        }
    }

    pub fn going_second(mut self) -> Self {
        self.hand_size = HAND_GOING_SECOND;
        self
    }

    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.max_steps = max_steps;
        self
    }

    fn sim(&self, iterations: usize) -> SimulationConfig {
        SimulationConfig {
            hand_size: self.hand_size,
            iterations,
            // A mesma semente em toda variante: common random numbers.
            seed: self.seed,
        }
    }
}

// ---------------------------------------------------------------------------
// Troca e seu resultado
// ---------------------------------------------------------------------------

/// Uma troca de uma copia: sai `remove`, entra `add`.
///
/// Como e sempre 1-por-1, o tamanho do main deck nao muda, e um main valido
/// continua valido entre `MAIN_MIN` e `MAIN_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Swap {
    pub remove: CardId,
    pub add: CardId,
}

impl Swap {
    pub fn new(remove: CardId, add: CardId) -> Self {
        Self { remove, add }
    }
}

/// Como um componente do objetivo reagiu a troca.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TermDelta {
    pub label: String,
    pub weight: f64,
    /// Probabilidade antes da troca.
    pub before: f64,
    /// Probabilidade depois da troca.
    pub after: f64,
    /// `after - before`. E o numero que o usuario quer ler.
    pub delta: f64,
    /// Margem de erro de 95% do proprio delta (conservadora, veja o topo).
    pub margin: f64,
}

impl TermDelta {
    /// O delta sobreviveu ao ruido de Monte Carlo?
    pub fn significant(&self) -> bool {
        self.delta.abs() > self.margin
    }

    /// Contribuicao do termo para o delta de score.
    pub fn weighted_delta(&self) -> f64 {
        self.weight * self.delta
    }
}

/// Avaliacao completa de uma troca.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwapEvaluation {
    pub swap: Swap,
    /// Um delta por componente do objetivo, na ordem dos termos. O total
    /// esconde que a troca ganhou 3.1% de starter e perdeu 1.8% em outra coisa;
    /// isto mostra.
    pub terms: Vec<TermDelta>,
    pub score_before: f64,
    pub score_after: f64,
    pub score_delta: f64,
    /// Margem de 95% do delta de score.
    pub score_margin: f64,
    /// Iteracoes usadas nesta avaliacao (triagem e refino usam valores
    /// diferentes, e a margem depende disso).
    pub iterations: usize,
    /// Grupos do objetivo que esta troca zera no main deck. Vazio no caso
    /// comum; quando nao, e um aviso para o usuario ler antes de aplicar.
    pub emptied_groups: Vec<String>,
}

impl SwapEvaluation {
    /// A troca e uma melhoria que sobrevive ao ruido?
    ///
    /// Exige delta positivo **e** maior que a margem. Um ganho de 0.2% com
    /// margem de 0.4% e um empate, nao uma melhoria.
    pub fn significant(&self) -> bool {
        self.score_delta > self.score_margin
    }

    /// Piora que sobrevive ao ruido.
    pub fn significant_regression(&self) -> bool {
        -self.score_delta > self.score_margin
    }
}

/// Por que o hill climbing parou.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// Nenhuma troca vizinha melhorou o score.
    NoImprovement,
    /// Houve ganho, mas dentro da margem de erro: indistinguivel de ruido.
    WithinNoise,
    /// Bateu em [`OptimizerConfig::max_steps`].
    StepLimit,
    /// Nao sobrou nenhuma troca legal (banlist, pool vazio).
    NoCandidates,
}

/// O que o hill climbing fez, do inicio ao fim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptimizationReport {
    /// As trocas aplicadas, na ordem.
    pub steps: Vec<SwapEvaluation>,
    pub initial_score: f64,
    pub final_score: f64,
    /// O main deck resultante, com o mesmo tamanho do original.
    pub final_main: Vec<CardId>,
    pub stopped_because: StopReason,
}

impl OptimizationReport {
    pub fn improved(&self) -> bool {
        !self.steps.is_empty()
    }

    pub fn score_delta(&self) -> f64 {
        self.final_score - self.initial_score
    }
}

// ---------------------------------------------------------------------------
// O otimizador
// ---------------------------------------------------------------------------

/// Busca local sobre trocas de uma copia.
///
/// Guarda apenas referencias: o deck original nunca e modificado, o hill
/// climbing trabalha numa copia e devolve o main final no relatorio.
#[derive(Debug)]
pub struct Optimizer<'a> {
    deck: &'a Deck,
    db: &'a CardDb,
    groups: &'a GroupSet,
    objective: &'a Objective,
    config: OptimizerConfig,
    /// Copias fora do main, por carta. A banlist conta as tres zonas, e essa
    /// parte nao muda durante a busca, entao vale pre-computar.
    outside_main: BTreeMap<CardId, usize>,
}

impl<'a> Optimizer<'a> {
    /// Monta o otimizador, validando deck e objetivo antes de qualquer
    /// simulacao: um nome de grupo errado vira erro imediato, nao depois de um
    /// milhao de iteracoes.
    pub fn new(
        deck: &'a Deck,
        db: &'a CardDb,
        groups: &'a GroupSet,
        objective: &'a Objective,
        config: OptimizerConfig,
    ) -> Result<Self> {
        if deck.main.len() < MAIN_MIN || deck.main.len() > MAIN_MAX {
            return Err(CoreError::MainDeckSize {
                found: deck.main.len(),
                min: MAIN_MIN,
                max: MAIN_MAX,
            });
        }
        objective.validate(groups)?;

        let mut outside_main: BTreeMap<CardId, usize> = BTreeMap::new();
        for &id in deck.extra.iter().chain(&deck.side) {
            *outside_main.entry(id).or_insert(0) += 1;
        }

        Ok(Self {
            deck,
            db,
            groups,
            objective,
            config,
            outside_main,
        })
    }

    pub fn config(&self) -> OptimizerConfig {
        self.config
    }

    /// Nome da carta, quando a base conhece; senao o passcode.
    fn card_name(&self, id: CardId) -> String {
        self.db
            .get(id)
            .map_or_else(|| id.to_string(), |c| c.name.clone())
    }

    /// Limite de copias da banlist. Carta desconhecida assume o teto das regras.
    fn max_copies(&self, id: CardId) -> usize {
        self.db
            .get(id)
            .map_or(DEFAULT_MAX_COPIES, crate::card::Card::max_copies)
    }

    /// Mede o objetivo inteiro num main deck, numa unica passada.
    fn measure(&self, main: &[CardId], iterations: usize) -> Result<Vec<SimulationResult>> {
        simulate_many(
            main,
            self.groups,
            &self.objective.conditions(),
            self.config.sim(iterations),
        )
    }

    /// Probabilidades do deck atual, com as iteracoes de refino.
    pub fn baseline(&self) -> Result<Vec<SimulationResult>> {
        self.measure(&self.deck.main, self.config.refine_iterations)
    }

    /// Score do deck atual.
    pub fn score(&self) -> Result<f64> {
        Ok(self.objective.score(&self.baseline()?))
    }

    /// Quantas copias existem somando as tres zonas, dado um main de trabalho.
    fn total_copies(&self, main: &[CardId], id: CardId) -> usize {
        let in_main = main.iter().filter(|&&c| c == id).count();
        in_main + self.outside_main.get(&id).copied().unwrap_or(0)
    }

    /// Recusa trocas ilegais antes de gastar Monte Carlo com elas.
    fn check_legal(&self, main: &[CardId], swap: Swap) -> Result<()> {
        if !main.contains(&swap.remove) {
            return Err(CoreError::UnknownCard(swap.remove));
        }
        // Trocar uma carta por ela mesma nao muda nada, e e legal por definicao.
        if swap.add == swap.remove {
            return Ok(());
        }
        let after = self.total_copies(main, swap.add) + 1;
        let max = self.max_copies(swap.add);
        if after > max {
            return Err(CoreError::CopyLimit {
                name: self.card_name(swap.add),
                found: after,
                max,
            });
        }
        Ok(())
    }

    /// Aplica a troca **no lugar**: a carta nova ocupa a posicao da antiga.
    ///
    /// Manter o layout estavel e o que faz os common random numbers valerem:
    /// a mesma semente sorteia as mesmas posicoes, entao as duas maos diferem
    /// so na carta trocada, e nao em todo o embaralhamento.
    fn apply(&self, main: &[CardId], swap: Swap) -> Result<Vec<CardId>> {
        let pos = main
            .iter()
            .position(|&c| c == swap.remove)
            .ok_or(CoreError::UnknownCard(swap.remove))?;
        let mut next = main.to_vec();
        next[pos] = swap.add;
        Ok(next)
    }

    /// Grupos do objetivo que existiam no main e somem depois da troca.
    fn emptied_groups(&self, before: &[CardId], after: &[CardId]) -> Vec<String> {
        self.objective
            .groups_used()
            .into_iter()
            .filter(|name| {
                let Some(members) = self.groups.members(name) else {
                    return false;
                };
                let had = before.iter().any(|id| members.contains(id));
                let has = after.iter().any(|id| members.contains(id));
                had && !has
            })
            .collect()
    }

    /// Avalia uma troca contra uma linha de base ja medida.
    ///
    /// `base` tem que ter vindo do mesmo `main` e das mesmas `iterations`,
    /// senao os deltas comparam coisas diferentes.
    fn evaluate_against(
        &self,
        main: &[CardId],
        base: &[SimulationResult],
        swap: Swap,
        iterations: usize,
    ) -> Result<SwapEvaluation> {
        self.check_legal(main, swap)?;
        let next = self.apply(main, swap)?;
        let after = self.measure(&next, iterations)?;

        let terms: Vec<TermDelta> = self
            .objective
            .terms
            .iter()
            .zip(base)
            .zip(&after)
            .map(|((t, b), a)| {
                let mb = b.margin_of_error();
                let ma = a.margin_of_error();
                TermDelta {
                    label: t.label.clone(),
                    weight: t.weight,
                    before: b.probability,
                    after: a.probability,
                    delta: a.probability - b.probability,
                    // Conservador: supoe independencia, que os common random
                    // numbers tornam falsa para melhor (variancia real menor).
                    margin: (mb * mb + ma * ma).sqrt(),
                }
            })
            .collect();

        let score_before = self.objective.score(base);
        let score_after = self.objective.score(&after);
        // Soma das margens ponderadas, de novo pelo lado conservador: os termos
        // tambem sao correlacionados entre si (mesmas maos), e somar em vez de
        // compor em quadratura so pode aumentar a margem.
        let score_margin = terms.iter().map(|t| t.weight.abs() * t.margin).sum();

        Ok(SwapEvaluation {
            swap,
            terms,
            score_before,
            score_after,
            score_delta: score_after - score_before,
            score_margin,
            iterations,
            emptied_groups: self.emptied_groups(main, &next),
        })
    }

    /// Avalia uma troca isolada contra o deck atual, com as iteracoes de refino.
    ///
    /// E a chamada que o usuario mais usa na pratica: "e se eu trocar isto por
    /// aquilo?".
    pub fn evaluate_swap(&self, swap: Swap) -> Result<SwapEvaluation> {
        let base = self.measure(&self.deck.main, self.config.refine_iterations)?;
        self.evaluate_against(&self.deck.main, &base, swap, self.config.refine_iterations)
    }

    /// Todas as trocas legais a partir do deck atual.
    ///
    /// `pool` sao os candidatos a entrar; vazio significa "as cartas que ja
    /// estao no main", que e o caso de ajustar ratios sem mudar a lista.
    pub fn candidate_swaps(&self, pool: &[CardId]) -> Vec<Swap> {
        self.candidates_for(&self.deck.main, pool)
    }

    fn candidates_for(&self, main: &[CardId], pool: &[CardId]) -> Vec<Swap> {
        let distinct: Vec<CardId> = {
            let set: BTreeSet<CardId> = main.iter().copied().collect();
            set.into_iter().collect()
        };
        let adds: Vec<CardId> = if pool.is_empty() {
            distinct.clone()
        } else {
            let set: BTreeSet<CardId> = pool.iter().copied().collect();
            set.into_iter().collect()
        };

        let mut out = Vec::new();
        for &remove in &distinct {
            for &add in &adds {
                if add == remove {
                    continue;
                }
                let swap = Swap::new(remove, add);
                // A legalidade depende de quem sai: tirar uma copia de A nao
                // abre vaga para uma 4a de B.
                if self.check_legal(main, swap).is_ok() {
                    out.push(swap);
                }
            }
        }
        out
    }

    /// Avalia um lote de trocas contra a mesma linha de base.
    fn evaluate_batch(
        &self,
        main: &[CardId],
        base: &[SimulationResult],
        swaps: &[Swap],
        iterations: usize,
    ) -> Result<Vec<SwapEvaluation>> {
        #[cfg(feature = "parallel")]
        {
            // Cada avaliacao tem semente fixa, entao o paralelismo nao muda o
            // resultado. O build de WASM desliga a feature e cai no laco abaixo.
            swaps
                .par_iter()
                .map(|&s| self.evaluate_against(main, base, s, iterations))
                .collect()
        }
        #[cfg(not(feature = "parallel"))]
        {
            swaps
                .iter()
                .map(|&s| self.evaluate_against(main, base, s, iterations))
                .collect()
        }
    }

    /// Triagem barata seguida de refino caro das finalistas.
    fn screen_and_refine(&self, main: &[CardId], pool: &[CardId]) -> Result<Vec<SwapEvaluation>> {
        let swaps = self.candidates_for(main, pool);
        if swaps.is_empty() {
            return Ok(Vec::new());
        }

        let screen_base = self.measure(main, self.config.screen_iterations)?;
        let mut screened =
            self.evaluate_batch(main, &screen_base, &swaps, self.config.screen_iterations)?;
        sort_by_delta(&mut screened);

        let keep = self.config.refine_candidates.max(1).min(screened.len());
        let finalists: Vec<Swap> = screened[..keep].iter().map(|e| e.swap).collect();

        let refine_base = self.measure(main, self.config.refine_iterations)?;
        let mut refined = self.evaluate_batch(
            main,
            &refine_base,
            &finalists,
            self.config.refine_iterations,
        )?;
        sort_by_delta(&mut refined);
        Ok(refined)
    }

    /// As melhores trocas a partir do deck atual, ja refinadas e ordenadas da
    /// melhor para a pior.
    ///
    /// Devolve no maximo [`OptimizerConfig::refine_candidates`] entradas. Inclui
    /// trocas insignificantes e ate pioras: cabe a quem le filtrar por
    /// [`SwapEvaluation::significant`].
    pub fn rank_swaps(&self, pool: &[CardId]) -> Result<Vec<SwapEvaluation>> {
        self.screen_and_refine(&self.deck.main, pool)
    }

    /// Hill climbing: aplica repetidamente a melhor troca enquanto houver
    /// melhoria que sobreviva ao ruido.
    pub fn hill_climb(&self, pool: &[CardId]) -> Result<OptimizationReport> {
        let mut main = self.deck.main.clone();
        let initial = self
            .objective
            .score(&self.measure(&main, self.config.refine_iterations)?);
        let mut steps: Vec<SwapEvaluation> = Vec::new();
        let mut score = initial;
        let mut stopped = StopReason::StepLimit;

        for _ in 0..self.config.max_steps {
            let ranked = self.screen_and_refine(&main, pool)?;
            if ranked.is_empty() {
                stopped = StopReason::NoCandidates;
                break;
            }

            let allowed = ranked.iter().find(|e| {
                (self.config.allow_emptying_groups || e.emptied_groups.is_empty())
                    && e.score_delta > 0.0
            });
            let Some(best) = allowed else {
                stopped = StopReason::NoImprovement;
                break;
            };
            if !best.significant() {
                // Ha ganho medido, mas e menor que a margem: parar aqui e
                // melhor do que passar a perseguir ruido.
                stopped = StopReason::WithinNoise;
                break;
            }

            main = self.apply(&main, best.swap)?;
            score = best.score_after;
            steps.push(best.clone());
        }

        Ok(OptimizationReport {
            steps,
            initial_score: initial,
            final_score: score,
            final_main: main,
            stopped_because: stopped,
        })
    }
}

/// Ordena da maior melhoria para a menor.
fn sort_by_delta(evals: &mut [SwapEvaluation]) {
    evals.sort_by(|a, b| {
        b.score_delta
            .partial_cmp(&a.score_delta)
            .unwrap_or(Ordering::Equal)
    });
}

// ---------------------------------------------------------------------------
// Testes
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Card, Frame, Supertype};

    const STARTER: CardId = 1;
    const GARNET: CardId = 2;
    const LIMITADA: CardId = 3;
    const FILLER_BASE: CardId = 100;

    fn carta(id: CardId, limit: Option<u8>) -> Card {
        Card {
            id,
            name: format!("Carta {id}"),
            supertype: Supertype::Monster,
            frame: Frame::Effect,
            desc: String::new(),
            archetype: None,
            attribute: None,
            race: None,
            level: Some(4),
            atk: Some(1000),
            def: Some(1000),
            limit,
        }
    }

    fn base() -> CardDb {
        let mut db = CardDb::new();
        db.insert(carta(STARTER, None));
        db.insert(carta(GARNET, None));
        db.insert(carta(LIMITADA, Some(1)));
        for id in FILLER_BASE..FILLER_BASE + 60 {
            db.insert(carta(id, None));
        }
        db
    }

    fn grupos() -> GroupSet {
        let mut g = GroupSet::new();
        g.insert("starter", [STARTER]);
        g.insert("garnet", [GARNET]);
        g
    }

    /// Main de 40 cartas: `starters` copias de STARTER, `garnets` de GARNET,
    /// `limitadas` de LIMITADA e enchimento distinto ate fechar 40.
    fn main_de_40(starters: usize, garnets: usize, limitadas: usize) -> Vec<CardId> {
        let mut m = vec![STARTER; starters];
        m.extend(std::iter::repeat_n(GARNET, garnets));
        m.extend(std::iter::repeat_n(LIMITADA, limitadas));
        let faltam = 40 - m.len();
        m.extend(FILLER_BASE..FILLER_BASE + faltam as CardId);
        assert_eq!(m.len(), 40);
        m
    }

    fn deck_de(main: Vec<CardId>) -> Deck {
        Deck {
            main,
            extra: Vec::new(),
            side: Vec::new(),
        }
    }

    fn objetivo_starter() -> Objective {
        Objective::new().with(ObjectiveTerm::maximize(
            "abre com starter",
            Condition::at_least("starter", 1),
        ))
    }

    fn config_de_teste() -> OptimizerConfig {
        OptimizerConfig {
            screen_iterations: 4_000,
            refine_iterations: 40_000,
            refine_candidates: 5,
            max_steps: 3,
            seed: 20_241_231,
            ..Default::default()
        }
    }

    #[test]
    fn troca_obvia_de_enchimento_por_starter_e_encontrada() {
        // Resposta conhecida: com 1 starter em 40, por mais um starter no lugar
        // de enchimento sobe P(abrir com starter) de ~12% para ~23%.
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        let melhor = &opt.rank_swaps(&[]).unwrap()[0];
        assert_eq!(
            melhor.swap.add, STARTER,
            "a melhor troca tem que trazer starter"
        );
        assert!(melhor.swap.remove != STARTER);
        assert!(melhor.significant(), "o ganho tem que superar a margem");
        assert!(
            melhor.score_delta > 0.05,
            "delta medido: {}",
            melhor.score_delta
        );
    }

    #[test]
    fn hill_climbing_sobe_ate_o_limite_de_copias() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        let rel = opt.hill_climb(&[]).unwrap();
        assert_eq!(rel.steps.len(), 2, "1 -> 3 copias sao dois passos");
        assert!(rel.steps.iter().all(|s| s.swap.add == STARTER));
        assert_eq!(rel.final_main.len(), 40, "troca 1-por-1 preserva o tamanho");
        assert_eq!(rel.final_main.iter().filter(|&&c| c == STARTER).count(), 3);
        assert!(rel.score_delta() > 0.1);
    }

    #[test]
    fn nunca_sugere_uma_quarta_copia() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(3, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        assert!(
            opt.candidate_swaps(&[]).iter().all(|s| s.add != STARTER),
            "carta ja com 3 copias nao pode entrar de novo"
        );
        let err = opt
            .evaluate_swap(Swap::new(FILLER_BASE, STARTER))
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::CopyLimit {
                found: 4,
                max: 3,
                ..
            }
        ));
    }

    #[test]
    fn respeita_carta_limitada_a_uma_copia() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 1));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        assert!(
            opt.candidate_swaps(&[]).iter().all(|s| s.add != LIMITADA),
            "a banlist limita a 1 copia"
        );
        let err = opt
            .evaluate_swap(Swap::new(FILLER_BASE, LIMITADA))
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::CopyLimit {
                found: 2,
                max: 1,
                ..
            }
        ));
    }

    #[test]
    fn copias_fora_do_main_contam_para_a_banlist() {
        // A regra de copias soma as tres zonas: 2 no main e 1 no side ja fecham.
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let mut deck = deck_de(main_de_40(2, 0, 0));
        deck.side.push(STARTER);
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        assert!(opt.candidate_swaps(&[]).iter().all(|s| s.add != STARTER));
    }

    #[test]
    fn peso_negativo_penaliza_e_os_deltas_saem_por_componente() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter().with(ObjectiveTerm::minimize(
            "abre com 2+ garnets",
            Condition::at_least("garnet", 2),
        ));
        let deck = deck_de(main_de_40(1, 2, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        // Tirar enchimento para por o 3o garnet: piora o termo penalizado e nao
        // mexe no starter.
        let ev = opt.evaluate_swap(Swap::new(FILLER_BASE, GARNET)).unwrap();
        assert_eq!(ev.terms.len(), 2, "um delta por componente");
        assert_eq!(ev.terms[0].label, "abre com starter");
        assert!(ev.terms[1].delta > 0.0, "mais garnet, mais chance de 2+");
        assert!(ev.terms[1].weighted_delta() < 0.0, "peso negativo penaliza");
        assert!(ev.score_delta < 0.0);
        assert!(ev.significant_regression());
    }

    #[test]
    fn troca_dentro_do_ruido_nao_vira_melhoria() {
        // Trocar um enchimento por outro enchimento nao muda nada que o
        // objetivo enxergue: o delta tem que ficar dentro da margem.
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        let ev = opt
            .evaluate_swap(Swap::new(FILLER_BASE, FILLER_BASE + 1))
            .unwrap();
        assert!(
            !ev.significant(),
            "delta {} vs margem {}",
            ev.score_delta,
            ev.score_margin
        );
        assert!(ev.score_margin > 0.0);
    }

    #[test]
    fn hill_climbing_para_quando_nao_ha_o_que_melhorar() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(3, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        let rel = opt.hill_climb(&[]).unwrap();
        assert!(!rel.improved());
        assert!(matches!(
            rel.stopped_because,
            StopReason::NoImprovement | StopReason::WithinNoise
        ));
        assert_eq!(rel.final_main, deck.main);
    }

    #[test]
    fn hill_climbing_respeita_o_teto_de_passos() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));
        let cfg = config_de_teste().with_max_steps(1);
        let opt = Optimizer::new(&deck, &db, &g, &obj, cfg).unwrap();

        let rel = opt.hill_climb(&[]).unwrap();
        assert_eq!(rel.steps.len(), 1);
        assert_eq!(rel.stopped_because, StopReason::StepLimit);
    }

    #[test]
    fn troca_que_zera_um_grupo_do_objetivo_e_sinalizada() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        let ev = opt
            .evaluate_swap(Swap::new(STARTER, FILLER_BASE + 50))
            .unwrap();
        assert_eq!(ev.emptied_groups, vec!["starter".to_string()]);
        assert_eq!(ev.terms[0].after, 0.0, "sem starter no deck, P = 0");
    }

    #[test]
    fn hill_climbing_nao_zera_grupo_por_padrao() {
        // Objetivo perverso: minimizar abrir com starter. A melhor jogada seria
        // tirar o unico starter, e e exatamente isso que o padrao recusa.
        let db = base();
        let g = grupos();
        let obj = Objective::new().with(ObjectiveTerm::minimize(
            "abre com starter",
            Condition::at_least("starter", 1),
        ));
        let deck = deck_de(main_de_40(1, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();
        let rel = opt.hill_climb(&[]).unwrap();
        assert!(!rel.improved());

        let mut cfg = config_de_teste();
        cfg.allow_emptying_groups = true;
        let solto = Optimizer::new(&deck, &db, &g, &obj, cfg).unwrap();
        let rel = solto.hill_climb(&[]).unwrap();
        assert_eq!(rel.steps.len(), 1);
        assert_eq!(rel.steps[0].swap.remove, STARTER);
        assert_eq!(rel.steps[0].emptied_groups, vec!["starter".to_string()]);
    }

    #[test]
    fn pool_externo_traz_cartas_de_fora_do_main() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(0, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        // Sem pool nao ha starter nenhum para entrar.
        let rel = opt.hill_climb(&[]).unwrap();
        assert!(!rel.improved());

        let rel = opt.hill_climb(&[STARTER]).unwrap();
        assert!(rel.improved());
        assert!(rel.steps.iter().all(|s| s.swap.add == STARTER));
        assert_eq!(rel.final_main.len(), 40);
    }

    #[test]
    fn mesma_semente_da_exatamente_o_mesmo_resultado() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();

        let a = opt.hill_climb(&[]).unwrap();
        let b = opt.hill_climb(&[]).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn sementes_diferentes_concordam_na_mesma_conclusao() {
        // Common random numbers deixam o delta estavel: o que muda entre
        // sementes e o ruido, nao a resposta.
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));
        let mut deltas = Vec::new();
        for seed in [1_u64, 2, 3] {
            let opt =
                Optimizer::new(&deck, &db, &g, &obj, config_de_teste().with_seed(seed)).unwrap();
            let ev = opt.evaluate_swap(Swap::new(FILLER_BASE, STARTER)).unwrap();
            assert!(ev.significant());
            deltas.push(ev.score_delta);
        }
        let max = deltas.iter().copied().fold(f64::MIN, f64::max);
        let min = deltas.iter().copied().fold(f64::MAX, f64::min);
        assert!(max - min < 0.01, "deltas instaveis: {deltas:?}");
    }

    #[test]
    fn deck_fora_do_tamanho_legal_e_erro() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(vec![STARTER; 10]);
        let err = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap_err();
        assert!(matches!(
            err,
            CoreError::MainDeckSize {
                found: 10,
                min: MAIN_MIN,
                max: MAIN_MAX
            }
        ));
    }

    #[test]
    fn grupo_desconhecido_no_objetivo_falha_antes_de_simular() {
        let db = base();
        let g = grupos();
        let obj = Objective::new().with(ObjectiveTerm::maximize(
            "typo",
            Condition::at_least("startr", 1),
        ));
        let deck = deck_de(main_de_40(1, 0, 0));
        let err = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap_err();
        assert_eq!(err, CoreError::UnknownGroup("startr".into()));
    }

    #[test]
    fn remover_carta_que_nao_esta_no_main_e_erro() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();
        let err = opt.evaluate_swap(Swap::new(GARNET, STARTER)).unwrap_err();
        assert_eq!(err, CoreError::UnknownCard(GARNET));
    }

    #[test]
    fn carta_fora_da_base_assume_o_teto_de_tres_copias() {
        let db = CardDb::new();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(3, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();
        let err = opt
            .evaluate_swap(Swap::new(FILLER_BASE, STARTER))
            .unwrap_err();
        assert!(matches!(err, CoreError::CopyLimit { max: 3, .. }));
    }

    #[test]
    fn margem_do_delta_encolhe_com_mais_iteracoes() {
        let db = base();
        let g = grupos();
        let obj = objetivo_starter();
        let deck = deck_de(main_de_40(1, 0, 0));

        let mut poucas = config_de_teste();
        poucas.refine_iterations = 2_000;
        let a = Optimizer::new(&deck, &db, &g, &obj, poucas)
            .unwrap()
            .evaluate_swap(Swap::new(FILLER_BASE, STARTER))
            .unwrap();

        let mut muitas = config_de_teste();
        muitas.refine_iterations = 100_000;
        let b = Optimizer::new(&deck, &db, &g, &obj, muitas)
            .unwrap()
            .evaluate_swap(Swap::new(FILLER_BASE, STARTER))
            .unwrap();

        assert!(b.score_margin < a.score_margin);
    }

    #[test]
    fn objetivo_vazio_nao_entra_em_panico() {
        let db = base();
        let g = grupos();
        let obj = Objective::new();
        let deck = deck_de(main_de_40(1, 0, 0));
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();
        assert_eq!(opt.score().unwrap(), 0.0);
        let rel = opt.hill_climb(&[]).unwrap();
        assert!(!rel.improved());
    }
    /// A funcionalidade inteira num teste: o deck nao tem starter nenhum, e
    /// o unico starter do mundo esta no pool. Trazer ele e a unica melhora
    /// possivel, entao o otimizador tem de encontra-la.
    #[test]
    fn pool_externo_traz_carta_que_nao_estava_no_deck() {
        let db = base();
        // 40 cartas sem um starter sequer.
        let deck = deck_de(main_de_40(0, 10, 0));
        let g = grupos();
        let obj = objetivo_starter();

        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();
        let r = opt.hill_climb(&[STARTER]).unwrap();

        assert!(
            r.improved(),
            "deveria melhorar; parou por {:?}",
            r.stopped_because
        );
        assert!(
            r.final_main.contains(&STARTER),
            "o starter do pool nao entrou no deck final"
        );
        assert_eq!(r.final_main.len(), 40, "o tamanho do main tem de se manter");
    }

    /// Sem pool o mesmo deck nao tem saida: ajustar ratios entre cartas que
    /// nao sao starter nunca produz um starter.
    #[test]
    fn sem_pool_o_mesmo_deck_nao_tem_o_que_fazer() {
        let db = base();
        let deck = deck_de(main_de_40(0, 10, 0));
        let g = grupos();
        let obj = objetivo_starter();

        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();
        let r = opt.hill_climb(&[]).unwrap();
        assert!(
            !r.final_main.contains(&STARTER),
            "nao havia de onde tirar um starter"
        );
    }

    /// O limite da banlist vale para quem vem de fora igual.
    #[test]
    fn pool_respeita_a_banlist() {
        let db = base();
        let deck = deck_de(main_de_40(0, 10, 0));
        let g = {
            let mut g = grupos();
            // LIMITADA e semi-restrita a 1 copia e conta como starter aqui.
            g.insert("starter", [STARTER, LIMITADA]);
            g
        };
        let obj = objetivo_starter();
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();
        let r = opt.hill_climb(&[LIMITADA]).unwrap();
        let copias = r.final_main.iter().filter(|&&c| c == LIMITADA).count();
        assert!(
            copias <= 1,
            "entraram {copias} copias de uma carta limitada a 1"
        );
    }

    /// Carta do pool que ja esta no deck nao pode gerar troca por si mesma.
    #[test]
    fn pool_com_carta_ja_presente_nao_gera_troca_nula() {
        let db = base();
        let deck = deck_de(main_de_40(3, 10, 0));
        let g = grupos();
        let obj = objetivo_starter();
        let opt = Optimizer::new(&deck, &db, &g, &obj, config_de_teste()).unwrap();
        let trocas = opt.candidate_swaps(&[STARTER]);
        assert!(
            trocas.iter().all(|t| t.remove != t.add),
            "troca de uma carta por ela mesma nao faz sentido"
        );
    }
}
