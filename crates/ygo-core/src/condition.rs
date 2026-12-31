//! A arvore de condicoes de combo.
//!
//! Combos reais nao cabem em "pelo menos 1 de X". Esta AST expressa coisas como
//! `(starter >= 1 AND bricks <= 2) OR (prosperity >= 1 AND engine >= 2)`, e a
//! simulacao avalia a condicao contra cada mao gerada.
//!
//! Este modulo e deliberadamente so a AST e o avaliador; o parser da sintaxe
//! textual mora em [`crate::dsl`] e constroi estes mesmos tipos.

use crate::card::CardId;
use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Comparacao entre a contagem de um grupo na mao e um limiar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CmpOp {
    AtLeast,
    AtMost,
    Exactly,
}

impl CmpOp {
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::AtLeast => ">=",
            Self::AtMost => "<=",
            Self::Exactly => "==",
        }
    }

    const fn test(self, found: usize, threshold: usize) -> bool {
        match self {
            Self::AtLeast => found >= threshold,
            Self::AtMost => found <= threshold,
            Self::Exactly => found == threshold,
        }
    }
}

/// Um grupo nomeado de cartas: "starter", "handtrap", "bricks".
///
/// Grupos sao conjuntos de passcodes, entao a mesma carta pode pertencer a
/// varios — uma Ash Blossom e handtrap e tambem alvo de busca.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSet {
    groups: BTreeMap<String, BTreeSet<CardId>>,
}

impl GroupSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Define (ou substitui) um grupo.
    pub fn insert<I: IntoIterator<Item = CardId>>(&mut self, name: impl Into<String>, ids: I) {
        self.groups.insert(name.into(), ids.into_iter().collect());
    }

    /// Acrescenta uma carta a um grupo, criando-o se preciso.
    pub fn add(&mut self, name: impl Into<String>, id: CardId) {
        self.groups.entry(name.into()).or_default().insert(id);
    }

    pub fn contains_group(&self, name: &str) -> bool {
        self.groups.contains_key(name)
    }

    pub fn members(&self, name: &str) -> Option<&BTreeSet<CardId>> {
        self.groups.get(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.groups.keys().map(String::as_str)
    }

    /// Quantas cartas da mao pertencem ao grupo, contando copias.
    pub fn count_in(&self, name: &str, hand: &[CardId]) -> Result<usize> {
        let set = self
            .groups
            .get(name)
            .ok_or_else(|| CoreError::UnknownGroup(name.to_string()))?;
        Ok(hand.iter().filter(|id| set.contains(id)).count())
    }
}

/// Uma condicao de combo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// Representacao externamente taggeada (o padrao do serde), nao interna:
// `#[serde(tag = "...")]` gera `TaggedSerializer` aninhado e monomorfiza sem
// fim em enums recursivas como esta. Limitacao conhecida do serde.
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// Sempre verdadeira. Util como neutro e para medir a linha de base.
    Always,
    /// Compara a contagem de um grupo na mao com um limiar.
    Count {
        group: String,
        op: CmpOp,
        n: usize,
    },
    All(Vec<Condition>),
    Any(Vec<Condition>),
    Not(Box<Condition>),
}

impl Condition {
    /// Acucar sintatico: `Condition::at_least("starter", 1)`.
    pub fn at_least(group: impl Into<String>, n: usize) -> Self {
        Self::Count {
            group: group.into(),
            op: CmpOp::AtLeast,
            n,
        }
    }

    pub fn at_most(group: impl Into<String>, n: usize) -> Self {
        Self::Count {
            group: group.into(),
            op: CmpOp::AtMost,
            n,
        }
    }

    pub fn exactly(group: impl Into<String>, n: usize) -> Self {
        Self::Count {
            group: group.into(),
            op: CmpOp::Exactly,
            n,
        }
    }

    pub fn and(self, other: Self) -> Self {
        Self::All(vec![self, other])
    }

    pub fn or(self, other: Self) -> Self {
        Self::Any(vec![self, other])
    }

    pub fn negate(self) -> Self {
        Self::Not(Box::new(self))
    }

    /// Confere que todo grupo citado existe.
    ///
    /// Vale chamar uma vez antes de simular: assim um nome errado vira um erro
    /// imediato em vez de falhar no meio de um milhao de iteracoes.
    pub fn validate(&self, groups: &GroupSet) -> Result<()> {
        match self {
            Self::Always => Ok(()),
            Self::Count { group, .. } => {
                if groups.contains_group(group) {
                    Ok(())
                } else {
                    Err(CoreError::UnknownGroup(group.clone()))
                }
            }
            Self::All(cs) | Self::Any(cs) => cs.iter().try_for_each(|c| c.validate(groups)),
            Self::Not(c) => c.validate(groups),
        }
    }

    /// Avalia a condicao contra uma mao.
    ///
    /// Assume que [`Condition::validate`] ja passou; um grupo desconhecido aqui
    /// e tratado como contagem zero para nao poder falhar dentro do laco quente.
    pub fn eval(&self, hand: &[CardId], groups: &GroupSet) -> bool {
        match self {
            Self::Always => true,
            Self::Count { group, op, n } => {
                let found = groups.count_in(group, hand).unwrap_or(0);
                op.test(found, *n)
            }
            // `All` vazio e verdadeiro e `Any` vazio e falso, como em logica classica.
            Self::All(cs) => cs.iter().all(|c| c.eval(hand, groups)),
            Self::Any(cs) => cs.iter().any(|c| c.eval(hand, groups)),
            Self::Not(c) => !c.eval(hand, groups),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grupos() -> GroupSet {
        let mut g = GroupSet::new();
        g.insert("starter", [1, 2, 3]);
        g.insert("handtrap", [10, 11]);
        g.insert("brick", [20]);
        g
    }

    #[test]
    fn conta_copias_e_nao_cartas_distintas() {
        let g = grupos();
        assert_eq!(g.count_in("starter", &[1, 1, 2, 99]).unwrap(), 3);
    }

    #[test]
    fn grupo_desconhecido_e_erro_na_contagem() {
        let g = grupos();
        assert_eq!(
            g.count_in("inexistente", &[1]).unwrap_err(),
            CoreError::UnknownGroup("inexistente".into())
        );
    }

    #[test]
    fn at_least_responde_a_pergunta_basica() {
        let g = grupos();
        assert!(Condition::at_least("starter", 1).eval(&[1, 99], &g));
        assert!(!Condition::at_least("starter", 2).eval(&[1, 99], &g));
    }

    #[test]
    fn at_most_e_exactly() {
        let g = grupos();
        assert!(Condition::at_most("brick", 1).eval(&[20, 1], &g));
        assert!(!Condition::at_most("brick", 0).eval(&[20, 1], &g));
        assert!(Condition::exactly("handtrap", 2).eval(&[10, 11, 1], &g));
    }

    #[test]
    fn combinacao_logica_composta() {
        let g = grupos();
        // (starter >= 1 AND brick <= 1) OR handtrap >= 2
        let c = Condition::at_least("starter", 1)
            .and(Condition::at_most("brick", 1))
            .or(Condition::at_least("handtrap", 2));

        assert!(c.eval(&[1, 20, 99], &g), "starter com 1 brick passa");
        assert!(c.eval(&[10, 11, 20], &g), "dois handtraps passam");
        assert!(!c.eval(&[20, 99, 98], &g), "so brick falha");
    }

    #[test]
    fn negacao_inverte() {
        let g = grupos();
        let c = Condition::at_least("starter", 1).negate();
        assert!(!c.eval(&[1], &g));
        assert!(c.eval(&[99], &g));
    }

    #[test]
    fn validate_detecta_grupo_inexistente_em_qualquer_profundidade() {
        let g = grupos();
        let c = Condition::at_least("starter", 1).or(Condition::at_least("typo", 1).negate());
        assert_eq!(
            c.validate(&g).unwrap_err(),
            CoreError::UnknownGroup("typo".into())
        );
    }

    #[test]
    fn validate_aceita_condicao_correta() {
        let g = grupos();
        assert!(Condition::at_least("starter", 1).validate(&g).is_ok());
        assert!(Condition::Always.validate(&g).is_ok());
    }

    #[test]
    fn listas_vazias_seguem_a_logica_classica() {
        let g = grupos();
        assert!(Condition::All(vec![]).eval(&[], &g));
        assert!(!Condition::Any(vec![]).eval(&[], &g));
    }

    #[test]
    fn serializa_para_json_e_volta() {
        let c = Condition::at_least("starter", 1).and(Condition::at_most("brick", 2));
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<Condition>(&json).unwrap(), c);
    }
}
