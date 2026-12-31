//! Classificacao heuristica de cartas a partir do texto de efeito.
//!
//! Nao existe base de dados que diga "isto e um starter" — essa informacao vive
//! no conhecimento tacito dos jogadores. O que existe e o texto da carta, e
//! padroes de redacao do Konami sao notavelmente consistentes: buscar e quase
//! sempre "add 1 ... from your Deck to your hand".
//!
//! Isto e uma heuristica, e erra. Por isso toda classificacao carrega as razoes
//! que a produziram, para o usuario poder discordar com conhecimento de causa,
//! e pode ser sobrescrita por curadoria manual.

use crate::card::{Card, Frame, Supertype};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

use regex::RegexSet;

/// O papel que a carta cumpre na mao inicial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Inicia o combo sozinho: busca ou invoca a partir do deck.
    Starter,
    /// Estende um combo ja iniciado: invoca a partir da mao.
    Extender,
    /// Interage no turno do oponente a partir da mao.
    HandTrap,
    /// Quebra um board estabelecido: remocao em massa.
    Boardbreaker,
    /// Precisa estar no deck mas e ruim de comprar.
    Garnet,
    /// Nada de especial: staple generico, pano de fundo.
    Filler,
}

impl Role {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Starter => "starter",
            Self::Extender => "extender",
            Self::HandTrap => "handtrap",
            Self::Boardbreaker => "boardbreaker",
            Self::Garnet => "garnet",
            Self::Filler => "filler",
        }
    }

    /// Se comprar esta carta sozinha tende a ser ruim.
    pub const fn is_dead_draw(self) -> bool {
        matches!(self, Self::Garnet)
    }
}

/// O veredito sobre uma carta, com a justificativa.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Classification {
    pub role: Role,
    /// Quao confiante a heuristica esta, de 0.0 a 1.0.
    pub confidence: f64,
    /// Os padroes que dispararam, em linguagem humana.
    pub reasons: Vec<String>,
}

impl Classification {
    fn new(role: Role, confidence: f64, reasons: Vec<String>) -> Self {
        Self {
            role,
            confidence: confidence.clamp(0.0, 1.0),
            reasons,
        }
    }
}

/// Um padrao de texto e o que ele significa.
struct Pattern {
    regex: &'static str,
    role: Role,
    weight: f64,
    reason: &'static str,
}

/// Os padroes, em ordem de especificidade.
///
/// O texto de carta ja chega normalizado em minusculo por
/// [`Card::normalized_desc`], entao os padroes sao todos minusculos.
const PATTERNS: &[Pattern] = &[
    // --- Starters: tocam o deck ---
    Pattern {
        regex: r"add 1[^.]{0,80}from your deck to your hand",
        role: Role::Starter,
        weight: 0.9,
        reason: "busca uma carta do deck para a mao",
    },
    Pattern {
        regex: r"special summon 1[^.]{0,80}from your deck",
        role: Role::Starter,
        weight: 0.95,
        reason: "invoca especialmente a partir do deck",
    },
    Pattern {
        regex: r"send 1[^.]{0,80}from your deck to the (gy|graveyard)",
        role: Role::Starter,
        weight: 0.75,
        reason: "manda do deck para o cemiterio",
    },
    Pattern {
        regex: r"excavate|look at the top \d+ cards of your deck",
        role: Role::Starter,
        weight: 0.5,
        reason: "escava o topo do deck",
    },
    // --- Extenders: tocam a mao ---
    Pattern {
        regex: r"special summon this card \(from your hand\)|special summon this card from your hand",
        role: Role::Extender,
        weight: 0.85,
        reason: "se invoca especialmente da mao",
    },
    Pattern {
        regex: r"special summon 1[^.]{0,60}from your hand",
        role: Role::Extender,
        weight: 0.7,
        reason: "invoca especialmente a partir da mao",
    },
    // --- Handtraps: agem no turno do oponente ---
    Pattern {
        regex: r"\(quick effect\)[^.]{0,60}discard this card",
        role: Role::HandTrap,
        weight: 0.95,
        reason: "efeito rapido descartando da mao",
    },
    Pattern {
        regex: r"during your opponent's turn",
        role: Role::HandTrap,
        weight: 0.6,
        reason: "age durante o turno do oponente",
    },
    Pattern {
        regex: r"you can discard this card",
        role: Role::HandTrap,
        weight: 0.7,
        reason: "ativa descartando da propria mao",
    },
    // --- Board breakers: remocao em massa ---
    Pattern {
        regex: r"destroy all|banish all",
        role: Role::Boardbreaker,
        weight: 0.8,
        reason: "remocao em massa",
    },
    Pattern {
        regex: r"destroy as many|send all cards",
        role: Role::Boardbreaker,
        weight: 0.7,
        reason: "limpa o campo",
    },
];

fn pattern_set() -> &'static RegexSet {
    static SET: OnceLock<RegexSet> = OnceLock::new();
    SET.get_or_init(|| {
        // Os padroes sao constantes do proprio crate e cobertos por teste,
        // entao uma regex invalida e bug de programacao, nao erro de runtime.
        RegexSet::new(PATTERNS.iter().map(|p| p.regex)).expect("padroes de classificacao invalidos")
    })
}

/// Classifica uma carta pelo texto de efeito.
///
/// Quando varios padroes casam, vence o de maior peso; os demais entram como
/// razoes secundarias, porque uma carta costuma cumprir mais de um papel.
pub fn classify(card: &Card) -> Classification {
    // Cartas de extra deck nunca sao compradas, entao papel de mao nao se aplica.
    if card.belongs_to_extra_deck() {
        return Classification::new(Role::Filler, 1.0, vec!["carta de extra deck".into()]);
    }

    let desc = card.normalized_desc();
    let hits: Vec<&Pattern> = pattern_set()
        .matches(&desc)
        .into_iter()
        .map(|i| &PATTERNS[i])
        .collect();

    if let Some(best) = hits.iter().max_by(|a, b| {
        a.weight
            .partial_cmp(&b.weight)
            .unwrap_or(std::cmp::Ordering::Equal)
    }) {
        let mut reasons: Vec<String> = vec![best.reason.to_string()];
        reasons.extend(
            hits.iter()
                .filter(|p| p.reason != best.reason)
                .map(|p| p.reason.to_string()),
        );
        return Classification::new(best.role, best.weight, reasons);
    }

    // Nenhum padrao casou. Monstro alto sem forma propria de se invocar e o
    // perfil classico de garnet: so serve no deck, e comprar e perder um card.
    if card.supertype == Supertype::Monster
        && card.frame != Frame::Ritual
        && card.level.is_some_and(|l| l >= 5)
    {
        return Classification::new(
            Role::Garnet,
            0.6,
            vec!["monstro de nivel 5 ou mais sem forma propria de se invocar".into()],
        );
    }

    Classification::new(Role::Filler, 0.3, vec!["nenhum padrao reconhecido".into()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::Attribute;

    fn carta(name: &str, desc: &str) -> Card {
        Card {
            id: 1,
            name: name.into(),
            supertype: Supertype::Monster,
            frame: Frame::Effect,
            desc: desc.into(),
            archetype: None,
            attribute: Some(Attribute::Dark),
            race: Some("Spellcaster".into()),
            level: Some(4),
            atk: Some(1500),
            def: Some(1000),
            limit: None,
        }
    }

    #[test]
    fn os_padroes_compilam() {
        // Protege contra uma regex quebrada entrar na tabela de constantes.
        assert_eq!(pattern_set().len(), PATTERNS.len());
    }

    #[test]
    fn busca_do_deck_e_starter() {
        let c = carta(
            "Buscador",
            "You can add 1 Level 4 monster from your Deck to your hand.",
        );
        let r = classify(&c);
        assert_eq!(r.role, Role::Starter);
        assert!(r.confidence > 0.8);
        assert!(!r.reasons.is_empty());
    }

    #[test]
    fn invocacao_do_deck_e_starter() {
        let c = carta(
            "Invocador",
            "Special Summon 1 Dragon monster from your Deck in Defense Position.",
        );
        assert_eq!(classify(&c).role, Role::Starter);
    }

    #[test]
    fn auto_invocacao_da_mao_e_extender() {
        let c = carta(
            "Extensor",
            "If you control a monster: You can Special Summon this card from your hand.",
        );
        assert_eq!(classify(&c).role, Role::Extender);
    }

    #[test]
    fn efeito_rapido_descartando_e_handtrap() {
        let c = carta(
            "Ash-like",
            "(Quick Effect): You can discard this card; negate that effect.",
        );
        assert_eq!(classify(&c).role, Role::HandTrap);
    }

    #[test]
    fn remocao_em_massa_e_boardbreaker() {
        let mut c = carta(
            "Tempestade",
            "Destroy all Spells and Traps your opponent controls.",
        );
        c.supertype = Supertype::Spell;
        c.frame = Frame::Spell;
        c.level = None;
        assert_eq!(classify(&c).role, Role::Boardbreaker);
    }

    #[test]
    fn monstro_alto_sem_efeito_relevante_e_garnet() {
        let mut c = carta("Garnet", "A legendary dragon of destruction.");
        c.level = Some(8);
        c.frame = Frame::Normal;
        let r = classify(&c);
        assert_eq!(r.role, Role::Garnet);
        assert!(r.role.is_dead_draw());
    }

    #[test]
    fn monstro_baixo_sem_efeito_e_filler_e_nao_garnet() {
        let mut c = carta("Vanilla", "A small beast.");
        c.level = Some(3);
        c.frame = Frame::Normal;
        assert_eq!(classify(&c).role, Role::Filler);
    }

    #[test]
    fn carta_de_extra_deck_nunca_recebe_papel_de_mao() {
        let mut c = carta(
            "Link",
            "2 monsters. You can Special Summon 1 monster from your Deck.",
        );
        c.frame = Frame::Link;
        let r = classify(&c);
        assert_eq!(r.role, Role::Filler);
        assert_eq!(r.reasons, vec!["carta de extra deck".to_string()]);
    }

    #[test]
    fn o_padrao_mais_forte_vence_e_os_outros_viram_razoes() {
        // Casa "special summon from deck" (0.95) e "discard this card" (0.70).
        let c = carta(
            "Hibrida",
            "You can discard this card; Special Summon 1 monster from your Deck.",
        );
        let r = classify(&c);
        assert_eq!(r.role, Role::Starter);
        assert!(r.reasons.len() >= 2, "razoes: {:?}", r.reasons);
    }

    #[test]
    fn texto_vazio_nao_entra_em_panico() {
        let mut c = carta("Sem texto", "");
        c.level = Some(1);
        assert_eq!(classify(&c).role, Role::Filler);
    }

    #[test]
    fn classificacao_independe_de_maiusculas() {
        let a = classify(&carta("A", "ADD 1 MONSTER FROM YOUR DECK TO YOUR HAND."));
        let b = classify(&carta("B", "add 1 monster from your deck to your hand."));
        assert_eq!(a.role, b.role);
        assert_eq!(a.role, Role::Starter);
    }
}
