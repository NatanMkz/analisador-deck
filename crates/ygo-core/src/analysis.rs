//! A analise completa de um deck: o tipo que o CLI e, depois, o WASM devolvem.

use crate::card::{CardId, Supertype};
use crate::classify::{Classification, Role, classify};
use crate::condition::{Condition, GroupSet};
use crate::db::CardDb;
use crate::deck::Deck;
use crate::error::Result;
use crate::overrides::Overrides;
use crate::simulation::{
    HAND_GOING_FIRST, HAND_GOING_SECOND, SimulationConfig, SimulationResult, simulate_many,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Contagens estruturais do deck.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Composition {
    pub main_size: usize,
    pub extra_size: usize,
    pub side_size: usize,
    pub monsters: usize,
    pub spells: usize,
    pub traps: usize,
    /// Quantas cartas do main cumprem cada papel.
    pub by_role: BTreeMap<String, usize>,
    /// Curva de niveis dos monstros do main.
    pub level_curve: BTreeMap<u8, usize>,
    /// Quantas cartas aparecem em 1, 2 e 3 copias.
    pub copy_spread: BTreeMap<usize, usize>,
}

/// Probabilidade de abrir com cada papel, jogando primeiro e por segundo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpeningOdds {
    pub role: String,
    pub copies: usize,
    pub going_first: f64,
    pub going_second: f64,
}

/// O relatorio completo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeckAnalysis {
    pub composition: Composition,
    pub opening: Vec<OpeningOdds>,
    /// Passcodes que nao foram encontrados na base.
    pub unknown_cards: Vec<CardId>,
    /// O veredito por carta, para o usuario poder auditar a heuristica.
    pub classifications: BTreeMap<CardId, Classification>,
}

/// Monta os grupos nomeados a partir da classificacao automatica.
///
/// Todo papel vira um grupo de mesmo nome, mais um grupo `any` com o deck
/// inteiro, util como denominador em condicoes.
pub fn groups_from_roles(deck: &Deck, db: &CardDb) -> (GroupSet, BTreeMap<CardId, Classification>) {
    groups_from_roles_with(deck, db, &Overrides::new())
}

/// Como [`groups_from_roles`], com correcoes manuais por cima da heuristica.
///
/// O override entra aqui, e nao dentro de `classify`, porque este e o unico
/// ponto por onde todo o resto passa: taxa de abertura, vulnerabilidade,
/// otimizador e grafo leem o papel daqui. Corrigir num lugar corrige em
/// todos, que e exatamente o que se espera ao consertar uma classificacao.
pub fn groups_from_roles_with(
    deck: &Deck,
    db: &CardDb,
    overrides: &Overrides,
) -> (GroupSet, BTreeMap<CardId, Classification>) {
    groups_from_roles_with_pool(deck, db, overrides, [])
}

/// Como [`groups_from_roles_with`], classificando tambem cartas de fora do
/// main que podem vir a entrar nele.
///
/// Sem isto o otimizador com pool externo nao funciona, e falha calado: uma
/// condicao conta `mao ∩ grupo`, entao carta que nao esta em grupo nenhum
/// contribui zero. Trazer um starter de fora nao mexeria em "abre com
/// starter", a troca nunca pareceria uma melhora, e a ferramenta diria
/// "nenhuma troca melhora o deck" com toda a confianca.
///
/// Incluir carta que nao esta no deck nao contamina a medida do deck atual:
/// o grupo so e consultado para cartas que sairam na mao, e o que nao esta
/// na lista nunca e comprado.
pub fn groups_from_roles_with_pool(
    deck: &Deck,
    db: &CardDb,
    overrides: &Overrides,
    pool: impl IntoIterator<Item = CardId>,
) -> (GroupSet, BTreeMap<CardId, Classification>) {
    let mut groups = GroupSet::new();
    let mut classifications = BTreeMap::new();

    // Garante que todo papel exista como grupo, mesmo vazio: assim uma
    // condicao que cita "handtrap" num deck sem handtrap da 0%, nao erro.
    for role in Role::ALL {
        groups.insert(role.label(), []);
    }

    let de_fora: Vec<CardId> = pool.into_iter().collect();
    for &id in deck.main.iter().chain(&de_fora) {
        if classifications.contains_key(&id) {
            continue;
        }
        if let Some(card) = db.get(id) {
            let c = match overrides.role_for(card) {
                Some(role) => Classification::manual(role),
                None => classify(card),
            };
            groups.add(c.role.label(), id);
            classifications.insert(id, c);
        }
    }

    // "any" tambem precisa das de fora, senao uma condicao escrita sobre
    // `any` deixaria de ver a carta no instante em que ela entrasse.
    groups.insert("any", deck.main.iter().chain(&de_fora).copied());
    (groups, classifications)
}

/// Analisa um deck de ponta a ponta.
pub fn analyze(deck: &Deck, db: &CardDb, iterations: usize) -> Result<DeckAnalysis> {
    analyze_with(deck, db, iterations, &Overrides::new())
}

/// Como [`analyze`], com correcoes manuais de papel.
pub fn analyze_with(
    deck: &Deck,
    db: &CardDb,
    iterations: usize,
    overrides: &Overrides,
) -> Result<DeckAnalysis> {
    let (groups, classifications) = groups_from_roles_with(deck, db, overrides);

    let mut composition = Composition {
        main_size: deck.main.len(),
        extra_size: deck.extra.len(),
        side_size: deck.side.len(),
        ..Default::default()
    };

    for &id in &deck.main {
        let Some(card) = db.get(id) else { continue };
        match card.supertype {
            Supertype::Monster => composition.monsters += 1,
            Supertype::Spell => composition.spells += 1,
            Supertype::Trap => composition.traps += 1,
        }
        if card.is_monster()
            && let Some(level) = card.level
        {
            *composition.level_curve.entry(level).or_insert(0) += 1;
        }
    }

    for (_, count) in deck.counts(crate::deck::Zone::Main) {
        *composition.copy_spread.entry(count).or_insert(0) += 1;
    }

    for (id, c) in &classifications {
        let copies = deck.copies_in_main(*id);
        *composition
            .by_role
            .entry(c.role.label().to_string())
            .or_insert(0) += copies;
    }

    // Uma passada de simulacao por tamanho de mao cobre todos os papeis.
    let roles: Vec<&str> = [
        Role::Starter,
        Role::Extender,
        Role::HandTrap,
        Role::Boardbreaker,
        Role::Consistency,
        Role::Interaction,
        Role::Garnet,
    ]
    .iter()
    .map(|r| r.label())
    .collect();

    let conditions: Vec<Condition> = roles.iter().map(|r| Condition::at_least(*r, 1)).collect();

    let first = run(deck, &groups, &conditions, HAND_GOING_FIRST, iterations)?;
    let second = run(deck, &groups, &conditions, HAND_GOING_SECOND, iterations)?;

    let opening = roles
        .iter()
        .enumerate()
        .map(|(i, role)| OpeningOdds {
            role: (*role).to_string(),
            copies: groups
                .members(role)
                .map_or(0, |set| set.iter().map(|id| deck.copies_in_main(*id)).sum()),
            going_first: first[i].probability,
            going_second: second[i].probability,
        })
        .collect();

    Ok(DeckAnalysis {
        composition,
        opening,
        unknown_cards: db.missing(&deck.main),
        classifications,
    })
}

fn run(
    deck: &Deck,
    groups: &GroupSet,
    conditions: &[Condition],
    hand_size: usize,
    iterations: usize,
) -> Result<Vec<SimulationResult>> {
    simulate_many(
        &deck.main,
        groups,
        conditions,
        SimulationConfig {
            hand_size,
            iterations,
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod testes_pool {
    use super::*;
    use crate::card::{Frame, Supertype};
    use crate::classify::Role;

    const NO_DECK: CardId = 1;
    const DE_FORA: CardId = 2;

    fn carta(id: CardId, desc: &str) -> crate::card::Card {
        crate::card::Card {
            id,
            name: format!("Carta {id}"),
            supertype: Supertype::Monster,
            frame: Frame::Effect,
            desc: desc.into(),
            archetype: None,
            attribute: None,
            race: None,
            level: Some(4),
            atk: Some(1000),
            def: Some(1000),
            limit: None,
        }
    }

    fn cenario() -> (Deck, CardDb) {
        let mut db = CardDb::new();
        db.insert(carta(NO_DECK, ""));
        db.insert(carta(DE_FORA, ""));
        let deck = Deck {
            main: vec![NO_DECK; 40],
            extra: vec![],
            side: vec![DE_FORA; 3],
        };
        (deck, db)
    }

    /// O comportamento antigo: sem pool, carta de fora nao existe nos grupos.
    #[test]
    fn sem_pool_a_carta_de_fora_fica_fora() {
        let (deck, db) = cenario();
        let (g, _) = groups_from_roles_with(&deck, &db, &Overrides::new());
        assert!(
            !g.members("any").is_some_and(|m| m.contains(&DE_FORA)),
            "nao deveria conhecer a carta de fora"
        );
    }

    /// O conserto: com pool, ela entra num grupo e em `any`.
    ///
    /// Sem isto o otimizador com pool externo responde "nenhuma troca
    /// melhora" por nao enxergar o que acabou de receber.
    #[test]
    fn com_pool_a_carta_de_fora_entra_nos_grupos() {
        let (deck, db) = cenario();
        let (g, cls) = groups_from_roles_with_pool(&deck, &db, &Overrides::new(), [DE_FORA]);
        assert!(
            g.members("any").is_some_and(|m| m.contains(&DE_FORA)),
            "deveria estar em any"
        );
        let papel = cls
            .get(&DE_FORA)
            .expect("deveria ter sido classificada")
            .role;
        assert!(
            g.members(papel.label())
                .is_some_and(|m| m.contains(&DE_FORA)),
            "deveria estar no grupo {}",
            papel.label()
        );
    }

    /// Incluir a de fora nao pode mexer no que ja estava.
    #[test]
    fn pool_nao_altera_a_classificacao_do_deck() {
        let (deck, db) = cenario();
        let (_, sem) = groups_from_roles_with(&deck, &db, &Overrides::new());
        let (_, com) = groups_from_roles_with_pool(&deck, &db, &Overrides::new(), [DE_FORA]);
        assert_eq!(sem.get(&NO_DECK), com.get(&NO_DECK));
    }

    /// Correcao manual tambem vale para quem vem de fora.
    #[test]
    fn override_alcanca_a_carta_do_pool() {
        let (deck, db) = cenario();
        let ov = crate::overrides::parse(&format!("{DE_FORA} = starter")).unwrap();
        let (g, cls) = groups_from_roles_with_pool(&deck, &db, &ov, [DE_FORA]);
        assert_eq!(cls[&DE_FORA].role, Role::Starter);
        assert!(g.members("starter").is_some_and(|m| m.contains(&DE_FORA)));
    }

    #[test]
    fn carta_do_pool_que_ja_esta_no_deck_nao_duplica() {
        let (deck, db) = cenario();
        let (g, _) = groups_from_roles_with_pool(&deck, &db, &Overrides::new(), [NO_DECK]);
        // `members` devolve conjunto, entao duplicata viraria um membro so;
        // o que se checa aqui e que nada explode e a carta segue presente.
        assert!(g.members("any").is_some_and(|m| m.contains(&NO_DECK)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Card, Frame};

    fn monstro(id: CardId, desc: &str, level: u8) -> Card {
        Card {
            id,
            name: format!("Carta {id}"),
            supertype: Supertype::Monster,
            frame: Frame::Effect,
            desc: desc.into(),
            archetype: None,
            attribute: None,
            race: None,
            level: Some(level),
            atk: Some(1000),
            def: Some(1000),
            limit: None,
        }
    }

    /// 3 starters, 3 garnets e 34 fillers.
    fn cenario() -> (Deck, CardDb) {
        let mut db = CardDb::new();
        db.insert(monstro(1, "Add 1 monster from your Deck to your hand.", 4));
        db.insert(monstro(2, "A plain dragon.", 8));
        for id in 100..134 {
            db.insert(monstro(id, "A small beast.", 3));
        }

        let mut main = vec![1, 1, 1, 2, 2, 2];
        main.extend(100..134);
        assert_eq!(main.len(), 40);

        (
            Deck {
                main,
                extra: vec![],
                side: vec![],
            },
            db,
        )
    }

    #[test]
    fn composicao_conta_as_zonas() {
        let (deck, db) = cenario();
        let a = analyze(&deck, &db, 10_000).unwrap();
        assert_eq!(a.composition.main_size, 40);
        assert_eq!(a.composition.monsters, 40);
        assert_eq!(a.composition.spells, 0);
    }

    #[test]
    fn papeis_contam_copias_e_nao_cartas_distintas() {
        let (deck, db) = cenario();
        let a = analyze(&deck, &db, 10_000).unwrap();
        assert_eq!(a.composition.by_role.get("starter"), Some(&3));
        assert_eq!(a.composition.by_role.get("garnet"), Some(&3));
    }

    #[test]
    fn odds_de_abertura_batem_com_a_hipergeometrica() {
        let (deck, db) = cenario();
        let a = analyze(&deck, &db, 100_000).unwrap();
        let starter = a.opening.iter().find(|o| o.role == "starter").unwrap();
        let exato = crate::hypergeom::chance_of_opening(40, 3, 5).unwrap();

        assert_eq!(starter.copies, 3);
        assert!(
            (starter.going_first - exato).abs() < 0.01,
            "simulado {:.4} vs exato {:.4}",
            starter.going_first,
            exato
        );
        assert!(starter.going_second > starter.going_first);
    }

    #[test]
    fn copy_spread_registra_as_proporcoes() {
        let (deck, db) = cenario();
        let a = analyze(&deck, &db, 1_000).unwrap();
        // Duas cartas em 3 copias, 34 cartas em 1 copia.
        assert_eq!(a.composition.copy_spread.get(&3), Some(&2));
        assert_eq!(a.composition.copy_spread.get(&1), Some(&34));
    }

    #[test]
    fn carta_fora_da_base_e_reportada_e_nao_quebra() {
        let (mut deck, db) = cenario();
        deck.main.push(999_999);
        let a = analyze(&deck, &db, 1_000).unwrap();
        assert_eq!(a.unknown_cards, vec![999_999]);
    }

    #[test]
    fn todo_papel_existe_como_grupo_mesmo_vazio() {
        let (deck, db) = cenario();
        let (groups, _) = groups_from_roles(&deck, &db);
        for role in ["starter", "extender", "handtrap", "boardbreaker", "garnet"] {
            assert!(groups.contains_group(role), "faltou o grupo {role}");
        }
    }

    #[test]
    fn analise_serializa_para_json() {
        let (deck, db) = cenario();
        let a = analyze(&deck, &db, 1_000).unwrap();
        let json = serde_json::to_string(&a).unwrap();
        assert!(json.contains("composition"));
    }
}
