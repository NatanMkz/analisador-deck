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
//!
//! # Limites conhecidos
//!
//! - Uma carta costuma cumprir mais de um papel (buscar E se invocar da mao).
//!   Sai um papel so, o de maior peso; os outros viram razoes secundarias, e a
//!   confianca cai quando a disputa foi apertada.
//! - A heuristica nao sabe *quando* um efeito esta disponivel. Um buscador que
//!   so dispara na End Phase ou ao virar material de Synchro parece igual a um
//!   buscador imediato, entao cartas como "Jet Synchron" saem como Starter
//!   quando na pratica sao extenders.
//! - Monstros Pendulum ficam de fora da deteccao de garnet: a escala da uso a
//!   carta na mao mesmo quando o monstro e impossivel de invocar. Isso perde
//!   garnets reais de decks Pendulum.
//! - Sinergia de arquetipo nao entra aqui: o texto de uma carta de arquetipo
//!   e lido com as mesmas regras de qualquer outra.
//!
//! Na duvida a heuristica prefere [`Role::Filler`] com confianca baixa a
//! afirmar um papel errado com confianca alta.

use crate::card::{Card, Frame};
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
    //
    // `label()` devolve "handtrap"; sem este rename o serde diria "hand_trap",
    // e o CLI e o site mostrariam nomes diferentes para o mesmo papel.
    #[serde(rename = "handtrap")]
    HandTrap,
    /// Quebra um board estabelecido: remocao em massa.
    Boardbreaker,
    /// Compra ou escava: nao faz jogada, melhora a consistencia.
    ///
    /// Papel novo. Antes cartas como "Pot of Prosperity" e "Trade-In" caiam
    /// em [`Role::Filler`], o que escondia o motor de consistencia do deck.
    Consistency,
    /// Disrupcao ou protecao pontual que nao se ativa da mao.
    ///
    /// Papel novo, para cartas tipo "Called by the Grave" e "Solemn Judgment":
    /// nao sao handtraps (nao saem da mao no turno do oponente) nem limpam o
    /// board, mas tambem nao sao pano de fundo.
    Interaction,
    /// Precisa estar no deck mas e ruim de comprar.
    Garnet,
    /// Nada de especial: staple generico, pano de fundo.
    Filler,
}

impl Role {
    /// Todos os papeis, na ordem em que fazem sentido ser lidos.
    ///
    /// Existe para que a lista viva num lugar so: `analysis::groups_from_roles`
    /// cria um grupo por papel e a validacao de condicao precisa saber quais
    /// nomes sao legitimos. Duas copias da lista divergiriam em silencio no
    /// dia em que um papel novo aparecesse.
    pub const ALL: [Self; 8] = [
        Self::Starter,
        Self::Extender,
        Self::HandTrap,
        Self::Boardbreaker,
        Self::Consistency,
        Self::Interaction,
        Self::Garnet,
        Self::Filler,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Starter => "starter",
            Self::Extender => "extender",
            Self::HandTrap => "handtrap",
            Self::Boardbreaker => "boardbreaker",
            Self::Consistency => "consistency",
            Self::Interaction => "interaction",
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
    /// Papel afirmado por uma pessoa, via arquivo de correcoes.
    ///
    /// Confianca 1.0 aqui nao e a heuristica se gabando: e a ausencia de
    /// heuristica. O motivo vai junto para o relatorio poder distinguir um
    /// papel deduzido de um papel decidido.
    pub fn manual(role: Role) -> Self {
        Self {
            role,
            confidence: 1.0,
            reasons: vec!["definido a mao".into()],
        }
    }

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

/// Quanto cada padrao extra do mesmo papel reforca o veredito.
///
/// Duas pistas independentes apontando para o mesmo papel valem mais do que
/// uma, mas nao muito mais: o segundo padrao costuma ser consequencia do
/// primeiro, nao evidencia nova.
const BONUS_POR_CORROBORACAO: f64 = 0.03;

/// Quantos padroes extras ainda contam como corroboracao.
const MAX_CORROBORACOES: usize = 2;

/// Abaixo desta diferenca de peso, o veredito e considerado disputado.
const MARGEM_DE_DISPUTA: f64 = 0.10;

/// Quanto a confianca cai quando o veredito foi disputado.
///
/// Preferimos admitir duvida a vender um papel errado com cara de certeza.
const PENALIDADE_DE_DISPUTA: f64 = 0.15;

/// Os padroes, agrupados por papel.
///
/// O texto ja chega minusculo e com espacos colapsados por
/// [`texto_para_analise`], entao os padroes sao todos minusculos.
///
/// As alternativas de "de onde" (`from your deck or gy`, ...) sao escritas
/// uma a uma de proposito: um coringa tipo `from your .*deck` casaria tambem
/// "from your Extra Deck", e invocar do extra nao e buscar do deck.
const PATTERNS: &[Pattern] = &[
    // --- Handtraps: a carta age a partir da mao, no turno do oponente ---
    Pattern {
        regex: r"\(quick effect\)[^.]{0,60}(you can )?discard this card",
        role: Role::HandTrap,
        weight: 0.95,
        reason: "efeito rapido descartando a propria carta da mao",
    },
    Pattern {
        // "Maxx C", "Effect Veiler", "Droll & Lock Bird": a redacao moderna
        // nao usa "discard", usa "send this card from your hand to the GY".
        regex: r"send this card from your hand[^.]{0,24}to the (gy|graveyard)",
        role: Role::HandTrap,
        weight: 0.92,
        reason: "manda a propria carta da mao para o cemiterio para ativar",
    },
    Pattern {
        // Cobre "Nibiru" e "Artifact Lancea": efeito rapido que custa a carta
        // na mao sem usar as palavras "discard" nem "send".
        regex: r"\(quick effect\)[^.]{0,220}from your hand",
        role: Role::HandTrap,
        weight: 0.90,
        reason: "efeito rapido que usa esta carta a partir da mao",
    },
    Pattern {
        // "Infinite Impermanence", "Evenly Matched": magia/armadilha jogavel
        // da mao. Para a Evenly o padrao de boardbreaker pesa mais e vence.
        regex: r"activate this card from your hand",
        role: Role::HandTrap,
        weight: 0.88,
        reason: "pode ser ativada direto da mao",
    },
    Pattern {
        regex: r"tribute this card from your hand",
        role: Role::HandTrap,
        weight: 0.85,
        reason: "tributa a propria carta a partir da mao",
    },
    Pattern {
        regex: r"you can discard this card",
        role: Role::HandTrap,
        weight: 0.82,
        reason: "ativa descartando a propria carta",
    },
    Pattern {
        regex: r"during (your opponent's|either player's) turn",
        role: Role::HandTrap,
        weight: 0.55,
        reason: "age durante o turno do oponente",
    },
    // --- Starters: tocam o deck ---
    Pattern {
        regex: r"special summon 1[^.]{0,110}from (your hand and/or deck|your hand or deck|your deck or hand|your deck or gy|your gy or deck|your deck|the deck)",
        role: Role::Starter,
        weight: 0.93,
        reason: "invoca especialmente a partir do deck",
    },
    Pattern {
        regex: r"add 1[^.]{0,110}from (your deck or gy|your gy or deck|your deck|the deck)[^.]{0,24}to (your|the) hand",
        role: Role::Starter,
        weight: 0.90,
        reason: "busca uma carta do deck para a mao",
    },
    Pattern {
        // "Diabellstar": colocar Set direto do deck e busca com outro nome.
        regex: r"set 1[^.]{0,80}from your deck",
        role: Role::Starter,
        weight: 0.90,
        reason: "coloca uma carta do deck direto no campo (set)",
    },
    Pattern {
        regex: r"send 1[^.]{0,90}from your deck to (the|your) (gy|graveyard)",
        role: Role::Starter,
        weight: 0.78,
        reason: "manda uma carta do deck para o cemiterio",
    },
    Pattern {
        // "Master with Eyes of Blue", "Deep Sea Diva": o gatilho na invocacao
        // normal e o que transforma a carta num ponto de partida de combo.
        regex: r"this card is normal (or special )?summoned[^.]{0,70}(add|special summon|send|set) ",
        role: Role::Starter,
        weight: 0.72,
        reason: "dispara ao ser invocado e ja mexe no deck ou no cemiterio",
    },
    // --- Extenders: tocam a mao ou o cemiterio ---
    Pattern {
        regex: r"special summon this card \(from your hand\)|special summon this card from your hand",
        role: Role::Extender,
        weight: 0.85,
        reason: "se invoca especialmente a partir da mao",
    },
    Pattern {
        regex: r"special summon 1[^.]{0,80}from your hand",
        role: Role::Extender,
        weight: 0.70,
        reason: "invoca especialmente outra carta da mao",
    },
    Pattern {
        regex: r"special summon 1[^.]{0,80}from your (gy|graveyard)",
        role: Role::Extender,
        weight: 0.62,
        reason: "reanima do cemiterio",
    },
    // --- Board breakers: desmontam um campo ja estabelecido ---
    Pattern {
        // "Evenly Matched". Pesa mais que "ativa da mao" porque o que define
        // a carta e o estrago, nao o lugar de onde ela sai.
        regex: r"make your opponent banish cards from their field",
        role: Role::Boardbreaker,
        weight: 0.92,
        reason: "faz o oponente banir o proprio campo",
    },
    Pattern {
        regex: r"negate the effects of face-up monsters your opponent currently controls",
        role: Role::Boardbreaker,
        weight: 0.90,
        reason: "anula o campo inteiro do oponente",
    },
    Pattern {
        // "Lava Golem", "Kaiju": tributa o board do oponente.
        regex: r"tributing \d+ monsters? (they control|your opponent controls)",
        role: Role::Boardbreaker,
        weight: 0.88,
        reason: "tributa monstros do proprio oponente",
    },
    Pattern {
        // "Forbidden Droplet".
        regex: r"effect monsters your opponent controls[^.]{0,130}effects are negated",
        role: Role::Boardbreaker,
        weight: 0.86,
        reason: "anula varios monstros do oponente de uma vez",
    },
    Pattern {
        regex: r"destroy all|banish all|destroy as many|send all cards",
        role: Role::Boardbreaker,
        weight: 0.85,
        reason: "remocao em massa",
    },
    Pattern {
        // "Super Polymerization": rouba material do campo do oponente.
        regex: r"using monsters from either field",
        role: Role::Boardbreaker,
        weight: 0.85,
        reason: "usa os monstros do oponente como material",
    },
    // --- Consistencia: compra e escavacao ---
    Pattern {
        regex: r"add 1 excavated card to your hand",
        role: Role::Consistency,
        weight: 0.84,
        reason: "escava e leva uma carta para a mao",
    },
    Pattern {
        regex: r"draw \d+ cards?",
        role: Role::Consistency,
        weight: 0.80,
        reason: "compra cartas",
    },
    Pattern {
        regex: r"excavate",
        role: Role::Consistency,
        weight: 0.78,
        reason: "escava o topo do deck",
    },
    Pattern {
        regex: r"look at the top \d+ cards of your deck",
        role: Role::Consistency,
        weight: 0.70,
        reason: "olha o topo do deck",
    },
    // --- Interacao pontual: nega, protege, responde ---
    Pattern {
        // "Called by the Grave".
        regex: r"banish it, and if you do[^.]{0,80}effects are negated",
        role: Role::Interaction,
        weight: 0.88,
        reason: "bane e anula um alvo no cemiterio do oponente",
    },
    Pattern {
        // "Crossout Designator".
        regex: r"declare 1 card name",
        role: Role::Interaction,
        weight: 0.88,
        reason: "declara um nome e anula a carta correspondente",
    },
    Pattern {
        regex: r"negate the summon or activation",
        role: Role::Interaction,
        weight: 0.86,
        reason: "anula invocacao ou ativacao",
    },
    Pattern {
        regex: r"take control of 1 monster your opponent controls",
        role: Role::Interaction,
        weight: 0.72,
        reason: "rouba um monstro do oponente",
    },
    Pattern {
        regex: r"change that target to face-down defense position",
        role: Role::Interaction,
        weight: 0.70,
        reason: "vira um monstro para baixo",
    },
    Pattern {
        regex: r"negate (that|the) (effect|activation)\b|negate its effects",
        role: Role::Interaction,
        weight: 0.55,
        reason: "anula um efeito pontual",
    },
];

/// Pistas de que a carta faz alguma coisa estando na mao.
///
/// Se nenhuma aparece, o monstro so serve depois de ja estar em campo ou no
/// cemiterio — que e exatamente a definicao pratica de garnet.
const PISTAS_DE_USO_NA_MAO: &[&str] = &[
    "from your hand",
    "from the hand",
    "in your hand",
    "discard this card",
    "without tributing",
];

fn pattern_set() -> &'static RegexSet {
    static SET: OnceLock<RegexSet> = OnceLock::new();
    SET.get_or_init(|| {
        // Os padroes sao constantes do proprio crate e cobertos por teste,
        // entao uma regex invalida e bug de programacao, nao erro de runtime.
        RegexSet::new(PATTERNS.iter().map(|p| p.regex)).expect("padroes de classificacao invalidos")
    })
}

/// Normaliza o texto alem do que [`Card::normalized_desc`] faz.
///
/// A API publica devolve aspas e apostrofos tipograficos em parte do acervo;
/// sem trocar por ASCII, padroes com `opponent's` deixam de casar sem aviso.
fn texto_para_analise(card: &Card) -> String {
    card.normalized_desc()
        .replace(['\u{2018}', '\u{2019}'], "'")
        .replace(['\u{201c}', '\u{201d}'], "\"")
}

/// Acumulador de evidencia de um papel.
struct Evidencia {
    role: Role,
    peso: f64,
    razoes: Vec<String>,
}

/// Avalia se a carta e um garnet, isto e, uma carta que o deck precisa ter mas
/// que e um card morto quando vem na mao de abertura.
///
/// A versao antiga olhava so `level >= 5`, o que marcava como garnet qualquer
/// handtrap alta ("Nibiru", nivel 11) e qualquer extender que se invoca sozinho
/// ("Kashtira Fenrir", nivel 7). O criterio real nao e o nivel: e nao ter
/// *nenhuma* forma de sair da mao. O nivel entra so para graduar a confianca,
/// porque um monstro de nivel baixo ainda pode ser invocado normalmente.
fn avaliacao_de_garnet(card: &Card, desc: &str) -> Option<Evidencia> {
    if !card.is_monster() || card.belongs_to_extra_deck() {
        return None;
    }

    // Ritual e Pendulum tem rota propria para fora da mao (a magia ritual, a
    // zona de pendulo), entao o criterio "nao sai da mao" nao se aplica.
    if matches!(card.frame, Frame::Ritual | Frame::Pendulum) {
        return None;
    }

    // Abaixo de 5 o monstro e invocavel normalmente sem tributo: pode ser
    // fraco, mas nao e um card morto.
    let nivel = card.level?;
    if nivel < 5 {
        return None;
    }

    if PISTAS_DE_USO_NA_MAO.iter().any(|p| desc.contains(p)) {
        return None;
    }

    let mut peso = if nivel >= 7 { 0.80 } else { 0.66 };
    let mut razao =
        format!("monstro de nivel {nivel} sem nenhuma forma de sair da mao por conta propria");

    // Vanilla alto e o garnet mais puro que existe: nao tem nem texto.
    if card.frame == Frame::Normal {
        peso += 0.06;
        razao.push_str(" e sem efeito nenhum");
    }

    Some(Evidencia {
        role: Role::Garnet,
        peso,
        razoes: vec![razao],
    })
}

/// Classifica uma carta pelo texto de efeito.
///
/// Cada padrao que casa vota num papel. Para cada papel vale o padrao mais
/// forte, com um bonus pequeno quando outros padroes do mesmo papel tambem
/// casaram. Vence o papel de maior peso; os demais entram como razoes
/// secundarias, porque uma carta costuma cumprir mais de um papel — e quando a
/// disputa foi apertada a confianca cai, para o relatorio nao mentir seguranca.
pub fn classify(card: &Card) -> Classification {
    // Cartas de extra deck nunca sao compradas, entao papel de mao nao se aplica.
    if card.belongs_to_extra_deck() {
        return Classification::new(Role::Filler, 1.0, vec!["carta de extra deck".into()]);
    }

    let desc = texto_para_analise(card);

    let mut evidencias: Vec<Evidencia> = Vec::new();
    for indice in pattern_set().matches(&desc) {
        let p = &PATTERNS[indice];
        match evidencias.iter_mut().find(|e| e.role == p.role) {
            Some(e) => {
                if p.weight > e.peso {
                    e.peso = p.weight;
                    e.razoes.insert(0, p.reason.to_string());
                } else {
                    e.razoes.push(p.reason.to_string());
                }
            }
            None => evidencias.push(Evidencia {
                role: p.role,
                peso: p.weight,
                razoes: vec![p.reason.to_string()],
            }),
        }
    }

    for e in &mut evidencias {
        let extras = (e.razoes.len() - 1).min(MAX_CORROBORACOES) as f64;
        e.peso = (e.peso + BONUS_POR_CORROBORACAO * extras).min(0.98);
    }

    if let Some(garnet) = avaliacao_de_garnet(card, &desc) {
        evidencias.push(garnet);
    }

    if evidencias.is_empty() {
        return Classification::new(Role::Filler, 0.3, vec!["nenhum padrao reconhecido".into()]);
    }

    // Desempate pelo rotulo so para a saida ser deterministica entre execucoes.
    evidencias.sort_by(|a, b| {
        b.peso
            .partial_cmp(&a.peso)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.role.label().cmp(b.role.label()))
    });

    let vencedor = &evidencias[0];
    let disputado = evidencias
        .get(1)
        .is_some_and(|segundo| vencedor.peso - segundo.peso < MARGEM_DE_DISPUTA);

    let confianca = if disputado {
        (vencedor.peso - PENALIDADE_DE_DISPUTA).max(0.35)
    } else {
        vencedor.peso
    };

    let mut reasons = vencedor.razoes.clone();
    if disputado {
        reasons.push("papel disputado por mais de um padrao: confianca reduzida".into());
    }
    for outra in &evidencias[1..] {
        for razao in &outra.razoes {
            reasons.push(format!("tambem sugere {}: {razao}", outra.role.label()));
        }
    }

    Classification::new(vencedor.role, confianca, reasons)
}

#[cfg(test)]
mod tests {

    #[test]
    fn all_lista_cada_papel_uma_vez() {
        // Este match e proposital: se um papel novo entrar no enum, ele para
        // de compilar e obriga quem acrescentou a olhar para `ALL`.
        for r in Role::ALL {
            match r {
                Role::Starter
                | Role::Extender
                | Role::HandTrap
                | Role::Boardbreaker
                | Role::Consistency
                | Role::Interaction
                | Role::Garnet
                | Role::Filler => {}
            }
        }

        let mut vistos: Vec<&str> = Role::ALL.iter().map(|r| r.label()).collect();
        vistos.sort_unstable();
        vistos.dedup();
        assert_eq!(vistos.len(), Role::ALL.len(), "papel repetido em Role::ALL");
    }
    use super::*;
    use crate::card::{Attribute, Supertype};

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

    /// Monstro de main deck com efeito.
    fn monstro(name: &str, nivel: u8, desc: &str) -> Card {
        let mut c = carta(name, desc);
        c.level = Some(nivel);
        c
    }

    /// Monstro normal (vanilla).
    fn vanilla(name: &str, nivel: u8, desc: &str) -> Card {
        let mut c = monstro(name, nivel, desc);
        c.frame = Frame::Normal;
        c
    }

    fn magia(name: &str, desc: &str) -> Card {
        let mut c = carta(name, desc);
        c.supertype = Supertype::Spell;
        c.frame = Frame::Spell;
        c.level = None;
        c.atk = None;
        c.def = None;
        c.race = None;
        c.attribute = None;
        c
    }

    fn armadilha(name: &str, desc: &str) -> Card {
        let mut c = magia(name, desc);
        c.supertype = Supertype::Trap;
        c.frame = Frame::Trap;
        c
    }

    #[test]
    fn os_padroes_compilam() {
        // Protege contra uma regex quebrada entrar na tabela de constantes.
        assert_eq!(pattern_set().len(), PATTERNS.len());
    }

    #[test]
    fn rotulos_de_papel_sao_unicos() {
        // Os rotulos viram nomes de grupo na DSL; dois papeis com o mesmo
        // rotulo fundiriam grupos silenciosamente.
        let rotulos = [
            Role::Starter,
            Role::Extender,
            Role::HandTrap,
            Role::Boardbreaker,
            Role::Consistency,
            Role::Interaction,
            Role::Garnet,
            Role::Filler,
        ]
        .map(Role::label);
        let mut ordenados = rotulos.to_vec();
        ordenados.sort_unstable();
        ordenados.dedup();
        assert_eq!(ordenados.len(), rotulos.len());
    }

    // --- Casos sinteticos, para fixar o comportamento da mecanica ---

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
        let c = carta(
            "Hibrida",
            "You can discard this card; Special Summon 1 monster from your Deck.",
        );
        let r = classify(&c);
        assert_eq!(r.role, Role::Starter);
        assert!(r.reasons.len() >= 2, "razoes: {:?}", r.reasons);
        assert!(
            r.reasons.iter().any(|m| m.contains("tambem sugere")),
            "razoes: {:?}",
            r.reasons
        );
    }

    #[test]
    fn disputa_apertada_derruba_a_confianca() {
        // Busca do deck (0.90) contra auto-invocacao da mao (0.85).
        let c = carta(
            "Ambigua",
            "You can Special Summon this card from your hand. \
             You can add 1 monster from your Deck to your hand.",
        );
        let r = classify(&c);
        assert_eq!(r.role, Role::Starter);
        assert!(r.confidence < 0.80, "confianca: {}", r.confidence);
        assert!(r.reasons.iter().any(|m| m.contains("disputado")));
    }

    #[test]
    fn texto_vazio_nao_entra_em_panico() {
        let mut c = carta("Sem texto", "");
        c.level = Some(1);
        let r = classify(&c);
        assert_eq!(r.role, Role::Filler);
        assert!(r.confidence <= 0.3);
    }

    #[test]
    fn classificacao_independe_de_maiusculas() {
        let a = classify(&carta("A", "ADD 1 MONSTER FROM YOUR DECK TO YOUR HAND."));
        let b = classify(&carta("B", "add 1 monster from your deck to your hand."));
        assert_eq!(a.role, b.role);
        assert_eq!(a.role, Role::Starter);
    }

    #[test]
    fn apostrofo_tipografico_nao_quebra_o_padrao() {
        let c = magia(
            "Tipografica",
            "Destroy all Spell and Trap Cards your opponent\u{2019}s side controls.",
        );
        assert_eq!(classify(&c).role, Role::Boardbreaker);
    }

    #[test]
    fn monstro_baixo_sem_efeito_e_filler_e_nao_garnet() {
        let c = vanilla("Vanilla", 3, "A small beast.");
        assert_eq!(classify(&c).role, Role::Filler);
    }

    #[test]
    fn monstro_alto_que_se_invoca_da_mao_nao_e_garnet() {
        // A regra antiga (nivel >= 5 sem padrao) marcaria isto como garnet.
        let c = monstro(
            "Alto porem jogavel",
            8,
            "You can Normal Summon this card without Tributing.",
        );
        assert_ne!(classify(&c).role, Role::Garnet);
    }

    #[test]
    fn ritual_nao_e_tratado_como_garnet() {
        let mut c = monstro("Ritualista", 8, "Must be Ritual Summoned.");
        c.frame = Frame::Ritual;
        assert_ne!(classify(&c).role, Role::Garnet);
    }

    // --- Validacao contra cartas reais ---
    //
    // Os textos abaixo foram copiados da API publica da YGOPRODeck
    // (db.ygoprodeck.com/api/v7/cardinfo.php), nao escritos de memoria.
    // Esta e a bateria que mede a heuristica de verdade: se mexer nos pesos,
    // e aqui que a regressao aparece.

    fn amostra_real() -> Vec<(Card, Role)> {
        vec![
            // --- Handtraps ---
            (
                monstro(
                    "Ash Blossom & Joyous Spring",
                    3,
                    "When a card or effect is activated that includes any of these effects (Quick Effect): You can discard this card; negate that effect. \u{25cf} Add a card from the Deck to the hand. \u{25cf} Special Summon from the Deck. \u{25cf} Send a card from the Deck to the GY. You can only use this effect of \"Ash Blossom & Joyous Spring\" once per turn.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Maxx \"C\"",
                    2,
                    "During either player's turn: You can send this card from your hand to the Graveyard; this turn, each time your opponent Special Summons a monster(s), immediately draw 1 card. You can only use 1 \"Maxx \"C\"\" per turn.",
                ),
                Role::HandTrap,
            ),
            (
                armadilha(
                    "Infinite Impermanence",
                    "Target 1 face-up monster your opponent controls; negate its effects (until the end of this turn), then, if this card was Set before activation and is on the field at resolution, for the rest of this turn all other Spell/Trap effects in this column are negated. If you control no cards, you can activate this card from your hand.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Effect Veiler",
                    1,
                    "During your opponent's Main Phase (Quick Effect): You can send this card from your hand to the GY, then target 1 Effect Monster your opponent controls; negate the effects of that face-up monster your opponent controls, until the end of this turn.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Ghost Ogre & Snow Rabbit",
                    3,
                    "When a monster on the field activates its effect, or when a Spell/Trap that is already face-up on the field activates its effect (Quick Effect): You can send this card from your hand or field to the GY; destroy that card on the field. You can only use this effect of \"Ghost Ogre & Snow Rabbit\" once per turn.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Ghost Belle & Haunted Mansion",
                    3,
                    "When a card or effect is activated that includes any of these effects (Quick Effect): You can discard this card; negate that activation. \u{25cf} Add a card(s) from the GY to the hand, Deck, and/or Extra Deck. \u{25cf} Special Summon a Monster Card(s) from the GY. \u{25cf} Banish a card(s) from the GY. You can only use this effect of \"Ghost Belle & Haunted Mansion\" once per turn.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "D.D. Crow",
                    1,
                    "(Quick Effect): You can discard this card to the GY, then target 1 card in your opponent's GY; banish that target.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Droll & Lock Bird",
                    1,
                    "If a card(s) is added from the Main Deck to your opponent's hand, except during the Draw Phase (Quick Effect): You can send this card from your hand to the GY; for the rest of this turn, cards cannot be added from either player's Main Deck to the hand.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Skull Meister",
                    4,
                    "When a card effect is activated in your opponent's GY (Quick Effect): You can send this card from your hand to the GY; negate that effect.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Dimension Shifter",
                    6,
                    "If you have no cards in your GY (Quick Effect): You can send this card from your hand to the GY; until the end of the next turn, any card sent to the GY is banished instead.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Nibiru, the Primal Being",
                    11,
                    "During the Main Phase, if your opponent Normal or Special Summoned 5 or more monsters this turn (Quick Effect): You can Tribute as many face-up monsters on the field as possible, and if you do, Special Summon this card from your hand, then Special Summon 1 \"Primal Being Token\" (Rock/LIGHT/Level 11/ATK ?/DEF ?) to your opponent's field. You can only use this effect of \"Nibiru, the Primal Being\" once per turn.",
                ),
                Role::HandTrap,
            ),
            (
                monstro(
                    "Artifact Lancea",
                    5,
                    "You can Set this card from your hand to your Spell & Trap Zone as a Spell. During your opponent's turn, if this Set card in the Spell & Trap Zone is destroyed and sent to your GY: Special Summon it. During your opponent's turn (Quick Effect): You can Tribute this card from your hand or face-up field; neither player can banish cards for the rest of this turn.",
                ),
                Role::HandTrap,
            ),
            // --- Starters ---
            (
                monstro(
                    "Snake-Eye Ash",
                    1,
                    "If this card is Normal or Special Summoned: You can add 1 Level 1 FIRE monster from your Deck to your hand. You can send 2 face-up cards you control to the GY, including this card; Special Summon 1 \"Snake-Eye\" monster from your hand or Deck, except \"Snake-Eye Ash\". You can only use each effect of \"Snake-Eye Ash\" once per turn.",
                ),
                Role::Starter,
            ),
            (
                monstro(
                    "Diabellstar the Black Witch",
                    7,
                    "You can Special Summon this card (from your hand) by sending 1 card from your hand or field to the GY. You can only Special Summon \"Diabellstar the Black Witch\" once per turn this way. You can only use each of the following effects of \"Diabellstar the Black Witch\" once per turn. If this card is Normal or Special Summoned: You can Set 1 \"Sinful Spoils\" Spell/Trap directly from your Deck. During your opponent's turn, if this card is sent from its owner's hand or field to the GY: You can send 1 card from your hand or field to the GY, and if you do, Special Summon this card.",
                ),
                Role::Starter,
            ),
            (
                monstro(
                    "Kashtira Fenrir",
                    7,
                    "If you control no monsters, you can Special Summon this card (from your hand). You can only use each of the following effects of \"Kashtira Fenrir\" once per turn. During your Main Phase: You can add 1 \"Kashtira\" monster from your Deck to your hand. When this card declares an attack, or if your opponent activates a monster effect (except during the Damage Step): You can target 1 face-up card your opponent controls; banish it, face-down.",
                ),
                Role::Starter,
            ),
            (
                monstro(
                    "Mathmech Circular",
                    4,
                    "You can send 1 \"Mathmech\" monster, except \"Mathmech Circular\", from your Deck to your GY; Special Summon this card from your hand, also you can only attack with 1 monster for the rest of this turn. If a \"Mathmech\" monster is Normal or Special Summoned to your field while you control this monster (except during the Damage Step): You can add 1 \"Mathmech\" Spell/Trap from your Deck to your hand. You can only use each effect of \"Mathmech Circular\" once per turn.",
                ),
                Role::Starter,
            ),
            (
                monstro(
                    "Master with Eyes of Blue",
                    1,
                    "When this card is Normal Summoned: You can target 1 Level 1 LIGHT Tuner in your GY; add it to your hand. You can shuffle this card from your GY into the Deck, then target 1 Effect Monster you control; send it to the GY, and if you do, Special Summon 1 \"Blue-Eyes\" monster from your GY, other than the sent monster. You can only use this effect of \"Master with Eyes of Blue\" once per turn.",
                ),
                Role::Starter,
            ),
            (
                monstro(
                    "Deep Sea Diva",
                    2,
                    "When this card is Normal Summoned: You can Special Summon 1 Level 3 or lower Sea Serpent monster from your Deck.",
                ),
                Role::Starter,
            ),
            (
                monstro(
                    "The White Stone of Ancients",
                    1,
                    "Once per turn, during the End Phase, if this card is in the GY because it was sent there this turn: You can Special Summon 1 \"Blue-Eyes\" monster from your Deck. You can banish this card from your GY, then target 1 \"Blue-Eyes\" monster in your GY; add it to your hand. You can only use this effect of \"The White Stone of Ancients\" once per turn.",
                ),
                Role::Starter,
            ),
            (
                monstro(
                    "Sangan",
                    3,
                    "If this card is sent from the field to the GY: Add 1 monster with 1500 or less ATK from your Deck to your hand, but you cannot activate cards, or the effects of cards, with that name for the rest of this turn. You can only use this effect of \"Sangan\" once per turn.",
                ),
                Role::Starter,
            ),
            (
                magia(
                    "Terraforming",
                    "Add 1 Field Spell from your Deck to your hand.",
                ),
                Role::Starter,
            ),
            (
                magia("Foolish Burial", "Send 1 monster from your Deck to the GY."),
                Role::Starter,
            ),
            (
                magia(
                    "Fiendsmith's Tract",
                    "Add 1 LIGHT Fiend monster from your Deck to your hand, then discard 1 card. You can banish this card from your GY; Fusion Summon 1 \"Fiendsmith\" Fusion Monster from your Extra Deck, using monsters from your hand or field. You can only use each effect of \"Fiendsmith's Tract\" once per turn.",
                ),
                Role::Starter,
            ),
            (
                magia(
                    "Original Sinful Spoils - Snake-Eye",
                    "Send 1 other face-up card you control to the GY; Special Summon 1 Level 1 FIRE monster from your hand or Deck. You can banish this card from your GY, then target 1 \"Snake-Eye\" or \"Diabellstar\" monster in your GY; add 1 Level 1 FIRE monster from your Deck to your hand, then place the targeted monster on the bottom of the Deck. You can only use 1 \"Original Sinful Spoils - Snake-Eye\" effect per turn, and only once that turn.",
                ),
                Role::Starter,
            ),
            (
                monstro(
                    "Destiny HERO - Malicious",
                    6,
                    "You can banish this card from your GY; Special Summon 1 \"Destiny HERO - Malicious\" from your Deck.",
                ),
                Role::Starter,
            ),
            // --- Extenders ---
            (
                monstro(
                    "Nemeses Corridor",
                    4,
                    "You can target 1 of your banished monsters, except \"Nemeses Corridor\"; Special Summon this card from your hand, and if you do, shuffle that target into the Deck. You can target 1 of your banished \"Nemeses\" monsters, except \"Nemeses Corridor\"; add it to your hand. You can only use each effect of \"Nemeses Corridor\" once per turn.",
                ),
                Role::Extender,
            ),
            (
                monstro(
                    "Dogmatika Maximus",
                    8,
                    "You can banish 1 Fusion, Synchro, Xyz, or Link Monster from your GY; Special Summon this card from your hand. During your Main Phase: You can activate this effect; send 2 monsters with different names from your Extra Deck to the GY, also your opponent sends 2 monsters from their Extra Deck to the GY, also you cannot Special Summon from the Extra Deck for the rest of this turn. You can only use each effect of \"Dogmatika Maximus\" once per turn.",
                ),
                Role::Extender,
            ),
            // --- Board breakers ---
            (
                magia("Raigeki", "Destroy all monsters your opponent controls."),
                Role::Boardbreaker,
            ),
            (
                magia(
                    "Harpie's Feather Duster",
                    "Destroy all Spell and Trap Cards your opponent controls.",
                ),
                Role::Boardbreaker,
            ),
            (
                magia(
                    "Lightning Storm",
                    "If you control no face-up cards: Activate 1 of these effects; \u{25cf} Destroy all Attack Position monsters your opponent controls. \u{25cf} Destroy all Spells and Traps your opponent controls. You can only activate 1 \"Lightning Storm\" per turn.",
                ),
                Role::Boardbreaker,
            ),
            (
                magia(
                    "Dark Ruler No More",
                    "Negate the effects of face-up monsters your opponent currently controls, until the end of this turn, also for the rest of this turn after this card resolves, your opponent takes no damage. Neither player can activate monster effects in response to this card's activation.",
                ),
                Role::Boardbreaker,
            ),
            (
                magia(
                    "Forbidden Droplet",
                    "Send any number of other cards from your hand and/or field to the GY; choose that many Effect Monsters your opponent controls, and until the end of this turn, their ATK is halved, also their effects are negated. In response to this card's activation, your opponent cannot activate cards, or the effects of cards, with the same original type (Monster/Spell/Trap) as the cards sent to the GY to activate this card. You can only activate 1 \"Forbidden Droplet\" per turn.",
                ),
                Role::Boardbreaker,
            ),
            (
                magia(
                    "Super Polymerization",
                    "Discard 1 card; Fusion Summon 1 Fusion Monster from your Extra Deck, using monsters from either field as Fusion Material. Neither player can activate cards or effects in response to this card's activation.",
                ),
                Role::Boardbreaker,
            ),
            (
                armadilha(
                    "Evenly Matched",
                    "At the end of the Battle Phase, if your opponent controls more cards than you do: You can make your opponent banish cards from their field face-down so they control the same number of cards as you do. If you control no cards, you can activate this card from your hand.",
                ),
                Role::Boardbreaker,
            ),
            (
                monstro(
                    "Lava Golem",
                    8,
                    "Cannot be Normal Summoned/Set. Must first be Special Summoned (from your hand) to your opponent's field by Tributing 2 monsters they control. You cannot Normal Summon/Set the turn you Special Summon this card. Once per turn, during your Standby Phase: Take 1000 damage.",
                ),
                Role::Boardbreaker,
            ),
            (
                monstro(
                    "Gameciel, the Sea Turtle Kaiju",
                    8,
                    "You can Special Summon this card (from your hand) to your opponent's field in Attack Position, by Tributing 1 monster they control. If your opponent controls a \"Kaiju\" monster, you can Special Summon this card (from your hand) in Attack Position. You can only control 1 \"Kaiju\" monster. When your opponent activates a card or effect, except \"Gameciel, the Sea Turtle Kaiju\" (Quick Effect): You can remove 2 Kaiju Counters from anywhere on the field; negate the activation, and if you do, banish that card.",
                ),
                Role::Boardbreaker,
            ),
            // --- Consistencia ---
            (
                magia(
                    "Pot of Prosperity",
                    "Banish 3 or 6 cards of your choice from your Extra Deck, face-down; for the rest of this turn after this card resolves, any damage your opponent takes is halved, also excavate cards from the top of your Deck equal to the number of cards banished, add 1 excavated card to your hand, place the rest on the bottom of your Deck in any order. You can only activate 1 \"Pot of Prosperity\" per turn. You cannot draw cards by card effects the turn you activate this card.",
                ),
                Role::Consistency,
            ),
            (
                magia(
                    "Pot of Extravagance",
                    "At the start of your Main Phase 1: Banish 3 or 6 random face-down cards from your Extra Deck, face-down; draw 1 card for every 3 cards banished. For the rest of this turn after this card resolves, you cannot draw any cards by card effects.",
                ),
                Role::Consistency,
            ),
            (
                magia(
                    "Pot of Duality",
                    "Excavate the top 3 cards of your Deck, add 1 of them to your hand, also, after that, shuffle the rest back into your Deck. You can only activate 1 \"Pot of Duality\" per turn. You cannot Special Summon during the turn you activate this card.",
                ),
                Role::Consistency,
            ),
            (
                magia(
                    "Upstart Goblin",
                    "Draw 1 card, then your opponent gains 1000 LP.",
                ),
                Role::Consistency,
            ),
            (
                magia(
                    "Allure of Darkness",
                    "Draw 2 cards, then banish 1 DARK monster from your hand, or, if you do not have any in your hand, send your entire hand to the GY.",
                ),
                Role::Consistency,
            ),
            (
                magia("Trade-In", "Discard 1 Level 8 monster; draw 2 cards."),
                Role::Consistency,
            ),
            (
                magia(
                    "Triple Tactics Talent",
                    "If your opponent has activated a monster effect during your Main Phase this turn: Activate 1 of these effects; \u{25cf} Draw 2 cards. \u{25cf} Take control of 1 monster your opponent controls until the End Phase. \u{25cf} Look at your opponent's hand, and choose 1 card from it to shuffle into the Deck. You can only activate 1 \"Triple Tactics Talent\" per turn.",
                ),
                Role::Consistency,
            ),
            // --- Interacao ---
            (
                magia(
                    "Called by the Grave",
                    "Target 1 monster in your opponent's GY; banish it, and if you do, until the end of the next turn, its effects are negated, as well as the activated effects and effects on the field of monsters with the same original name.",
                ),
                Role::Interaction,
            ),
            (
                magia(
                    "Crossout Designator",
                    "Declare 1 card name; banish 1 of that declared card from your Main Deck, and if you do, negate its effects, as well as the activated effects and effects on the field of cards with the same original name, until the end of this turn. You can only activate 1 \"Crossout Designator\" per turn.",
                ),
                Role::Interaction,
            ),
            (
                armadilha(
                    "Solemn Judgment",
                    "When a monster(s) would be Summoned, OR a Spell/Trap Card is activated: Pay half your LP; negate the Summon or activation, and if you do, destroy that card.",
                ),
                Role::Interaction,
            ),
            (
                magia(
                    "Book of Moon",
                    "Target 1 face-up monster on the field; change that target to face-down Defense Position.",
                ),
                Role::Interaction,
            ),
            // --- Garnets ---
            (
                vanilla(
                    "Blue-Eyes White Dragon",
                    8,
                    "This legendary dragon is a powerful engine of destruction. Virtually invincible, very few have faced this awesome creature and lived to tell the tale.",
                ),
                Role::Garnet,
            ),
            (
                vanilla(
                    "Red-Eyes Black Dragon",
                    7,
                    "A ferocious dragon with a deadly attack.",
                ),
                Role::Garnet,
            ),
            (
                monstro(
                    "Doomking Balerdroch",
                    8,
                    "During the Standby Phase, if a face-up card is in a Field Zone and this card is in your GY: You can Special Summon this card in Defense Position. You can only use this effect of \"Doomking Balerdroch\" once per turn. Once per Chain, when a Zombie monster, except \"Doomking Balerdroch\", activates its effect (except during the Damage Step) (Quick Effect): You can apply 1 of these effects (but you cannot apply that same effect of \"Doomking Balerdroch\" again this turn). \u{25cf} Negate that effect. \u{25cf} Banish 1 monster from the field or GY.",
                ),
                Role::Garnet,
            ),
        ]
    }

    #[test]
    fn a_amostra_real_tem_tamanho_minimo_e_cobre_todos_os_papeis() {
        let amostra = amostra_real();
        assert!(amostra.len() >= 25, "amostra pequena: {}", amostra.len());
        for papel in [
            Role::Starter,
            Role::Extender,
            Role::HandTrap,
            Role::Boardbreaker,
            Role::Consistency,
            Role::Interaction,
            Role::Garnet,
        ] {
            assert!(
                amostra.iter().any(|(_, esperado)| *esperado == papel),
                "papel sem caso real na amostra: {}",
                papel.label()
            );
        }
    }

    #[test]
    fn classifica_corretamente_a_amostra_de_cartas_reais() {
        let mut erros = Vec::new();
        let amostra = amostra_real();
        for (card, esperado) in &amostra {
            let obtido = classify(card);
            if obtido.role != *esperado {
                erros.push(format!(
                    "{}: esperado {}, obtido {} (confianca {:.2}, razoes {:?})",
                    card.name,
                    esperado.label(),
                    obtido.role.label(),
                    obtido.confidence,
                    obtido.reasons
                ));
            }
        }
        assert!(
            erros.is_empty(),
            "{} de {} cartas reais classificadas errado:\n{}",
            erros.len(),
            amostra.len(),
            erros.join("\n")
        );
    }

    #[test]
    fn toda_classificacao_da_amostra_traz_pelo_menos_uma_razao() {
        for (card, _) in amostra_real() {
            let r = classify(&card);
            assert!(!r.reasons.is_empty(), "sem razoes: {}", card.name);
            assert!(
                r.confidence > 0.0 && r.confidence <= 1.0,
                "confianca fora de faixa em {}: {}",
                card.name,
                r.confidence
            );
        }
    }

    #[test]
    fn handtraps_altas_nao_sao_confundidas_com_garnet() {
        // A regressao mais cara da versao antiga: "Nibiru" (nivel 11) e
        // "Dimension Shifter" (nivel 6) caiam como garnet ou filler.
        for (card, esperado) in amostra_real() {
            if esperado == Role::HandTrap {
                assert_ne!(
                    classify(&card).role,
                    Role::Garnet,
                    "handtrap virou garnet: {}",
                    card.name
                );
            }
        }
    }

    #[test]
    fn nenhuma_carta_real_da_amostra_cai_em_filler() {
        // Toda carta da amostra foi escolhida por ter um papel claro; cair em
        // filler aqui significa que a heuristica perdeu a redacao.
        for (card, _) in amostra_real() {
            let r = classify(&card);
            assert_ne!(r.role, Role::Filler, "caiu em filler: {}", card.name);
        }
    }
}
