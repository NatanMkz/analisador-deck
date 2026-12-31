//! Importacao de decklists exportadas por outras ferramentas.
//!
//! Tres formatos sao aceitos, e o formato e detectado sozinho:
//!
//! 1. **`.ydk`** (EDOPro/YGOPro) — passcodes com secoes explicitas.
//! 2. **JSON do Tabletop Simulator** (YGOPRODeck) — um vetor de strings com os
//!    passcodes, sem nenhum marcador de secao.
//! 3. **Lista textual** (YGOPRODeck) — `3 Ash Blossom & Joyous Spring`, com
//!    cabecalhos `== MONSTER CARDS (n cards) ==`.
//!
//! # O problema das zonas
//!
//! Os tres sabem coisas diferentes sobre em que zona cada carta esta, e fingir
//! que sao equivalentes produz deck errado em silencio. Dai [`Zoning`]:
//!
//! - O `.ydk` informa e acerta.
//! - A lista textual informa e **erra**: ha exportacoes reais do YGOPRODeck em
//!   que todas as cartas caem em `MONSTER CARDS` e as demais secoes ficam com
//!   `(0 cards)`, mesmo havendo magicas e extra deck na lista. Por isso os
//!   cabecalhos sao conferidos contra a base e descartados quando mentem.
//! - O JSON do Tabletop Simulator nao informa nada. O extra deck ainda da para
//!   deduzir pela moldura da carta, mas **main e side sao indistinguiveis**:
//!   sao passcodes soltos na mesma lista, ordenados. Nao ha heuristica honesta
//!   para separa-los, entao a importacao poe tudo no main e avisa.

use crate::card::CardId;
use crate::db::CardDb;
use crate::deck::{Deck, Zone};
use serde::{Deserialize, Serialize};

/// Os formatos que a importacao reconhece.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Ydk,
    TabletopJson,
    TextList,
}

impl Format {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ydk => "arquivo .ydk",
            Self::TabletopJson => "JSON do Tabletop Simulator",
            Self::TextList => "lista textual",
        }
    }
}

/// O quanto da para confiar na zona que o formato informa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Zoning {
    /// Informa e acerta.
    Explicit,
    /// Informa, mas ja se viu errar; confira contra a base.
    Declared,
    /// Nao informa nada.
    Absent,
}

/// Como a carta foi referenciada na origem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardRef {
    Id(CardId),
    Name(String),
}

/// Uma linha da lista importada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub card: CardRef,
    pub copies: usize,
    /// A zona que o formato afirmou, quando afirmou alguma.
    pub declared_zone: Option<Zone>,
}

/// O resultado do parsing, antes de resolver contra a base de cartas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Import {
    pub format: Format,
    pub zoning: Zoning,
    pub entries: Vec<Entry>,
}

impl Import {
    /// Quantas cartas ao todo, contando copias.
    pub fn total(&self) -> usize {
        self.entries.iter().map(|e| e.copies).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Observacoes que o usuario precisa ver.
///
/// Nao sao erros: a importacao segue. Sao as decisoes que foram tomadas por
/// ele, e que ele pode querer corrigir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Note {
    /// As secoes declaradas contradiziam a base e foram descartadas.
    SectionsIgnored { exemplo: String },
    /// Nao foi possivel separar main de side; tudo foi para o main.
    SideIndistinguishable { cartas: usize },
    /// Nome nao encontrado na base.
    NameNotFound { nome: String },
    /// Passcode nao encontrado na base.
    IdNotFound { id: CardId },
    /// Carta de extra deck que a origem colocava no main (ou o contrario).
    ZoneCorrected { nome: String, de: Zone, para: Zone },
}

impl Note {
    /// Mensagem pronta para exibir, em portugues.
    pub fn message(&self) -> String {
        match self {
            Self::SectionsIgnored { exemplo } => format!(
                "as secoes declaradas na origem contradizem a base (ex.: {exemplo}); \
                 as zonas foram refeitas pela moldura de cada carta"
            ),
            Self::SideIndistinguishable { cartas } => format!(
                "nao deu para separar main de side: as {cartas} cartas que nao sao de \
                 extra deck foram todas para o main. Se o deck tem side, exporte em \
                 .ydk (EDOPro) ou mova as cartas a mao — a origem nao marcou a secao"
            ),
            Self::NameNotFound { nome } => format!("carta nao encontrada pelo nome: {nome:?}"),
            Self::IdNotFound { id } => format!("passcode nao encontrado na base: {id}"),
            Self::ZoneCorrected { nome, de, para } => {
                format!("{nome} foi movida de {} para {}", de.label(), para.label())
            }
        }
    }
}

/// O deck importado e pronto para analise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Imported {
    pub deck: Deck,
    pub format: Format,
    pub notes: Vec<Note>,
}

impl Imported {
    /// Se algo precisa da atencao do usuario.
    pub fn has_notes(&self) -> bool {
        !self.notes.is_empty()
    }

    /// Nomes e passcodes que a base nao resolveu.
    pub fn missing(&self) -> Vec<&Note> {
        self.notes
            .iter()
            .filter(|n| matches!(n, Note::NameNotFound { .. } | Note::IdNotFound { .. }))
            .collect()
    }
}

/// Descobre o formato pelo conteudo.
///
/// A deteccao olha estrutura, nao extensao de arquivo: a mesma funcao serve
/// para texto colado numa caixa do site.
pub fn detect(input: &str) -> Option<Format> {
    let t = input.trim_start();
    if t.is_empty() {
        return None;
    }
    if t.starts_with('[') {
        return Some(Format::TabletopJson);
    }
    // Marcadores de secao do .ydk sao inconfundiveis.
    if input.lines().any(|l| {
        let l = l.trim().to_ascii_lowercase();
        l == "#main" || l == "#extra" || l == "!side"
    }) {
        return Some(Format::Ydk);
    }
    // Sobra a lista textual: linhas "N Nome" ou cabecalhos "== ... ==".
    if input
        .lines()
        .any(|l| l.trim_start().starts_with("==") || linha_de_quantidade(l.trim()).is_some())
    {
        return Some(Format::TextList);
    }
    None
}

/// Interpreta a entrada, detectando o formato.
pub fn parse(input: &str) -> Option<Import> {
    match detect(input)? {
        Format::Ydk => Some(parse_ydk(input)),
        Format::TabletopJson => Some(parse_tabletop(input)),
        Format::TextList => Some(parse_text_list(input)),
    }
}

fn parse_ydk(input: &str) -> Import {
    // Um `.ydk` malformado vira deck vazio aqui em vez de erro: quem quer o
    // erro com numero de linha chama `ydk::parse` direto.
    let deck = crate::ydk::parse(input).unwrap_or_default();
    let mut entries = Vec::new();
    for (zona, ids) in [
        (Zone::Main, &deck.main),
        (Zone::Extra, &deck.extra),
        (Zone::Side, &deck.side),
    ] {
        for &id in ids {
            entries.push(Entry {
                card: CardRef::Id(id),
                copies: 1,
                declared_zone: Some(zona),
            });
        }
    }
    Import {
        format: Format::Ydk,
        zoning: Zoning::Explicit,
        entries,
    }
}

/// Le o vetor de strings do Tabletop Simulator.
///
/// Em vez de desserializar JSON de verdade, colhe todo token entre aspas e
/// fica com os que sao so digitos. Isso dispensa uma dependencia nova e, de
/// quebra, ignora naturalmente o primeiro elemento, que e a URL de origem
/// ("Exported from https://..."), alem de qualquer outro metadado que a
/// ferramenta resolva incluir depois.
fn parse_tabletop(input: &str) -> Import {
    let mut entries = Vec::new();
    for token in tokens_entre_aspas(input) {
        if !token.is_empty()
            && token.bytes().all(|b| b.is_ascii_digit())
            && let Ok(id) = token.parse::<CardId>()
        {
            entries.push(Entry {
                card: CardRef::Id(id),
                copies: 1,
                declared_zone: None,
            });
        }
    }
    Import {
        format: Format::TabletopJson,
        zoning: Zoning::Absent,
        entries,
    }
}

/// Extrai o conteudo de cada string JSON, tratando escapes.
fn tokens_entre_aspas(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut atual = String::new();
    let mut dentro = false;
    let mut escapado = false;

    for c in input.chars() {
        if dentro {
            if escapado {
                atual.push(c);
                escapado = false;
            } else if c == '\\' {
                escapado = true;
            } else if c == '"' {
                out.push(std::mem::take(&mut atual));
                dentro = false;
            } else {
                atual.push(c);
            }
        } else if c == '"' {
            dentro = true;
        }
    }
    out
}

/// Separa `3 Ash Blossom & Joyous Spring` em (3, nome).
///
/// Aceita tambem `3x Nome` e `Nome` solto, que valem 1 copia. Uma linha que
/// comeca com digitos mas nao tem nome depois nao e linha de quantidade.
fn linha_de_quantidade(linha: &str) -> Option<(usize, &str)> {
    let linha = linha.trim();
    if linha.is_empty() {
        return None;
    }
    let digitos: String = linha.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digitos.is_empty() {
        return None;
    }
    let resto = &linha[digitos.len()..];
    // "3x Nome" e "3 Nome"; sem o separador seria parte do proprio nome.
    let resto = resto
        .strip_prefix('x')
        .or_else(|| resto.strip_prefix('X'))
        .unwrap_or(resto);
    let nome = resto.trim();
    if nome.is_empty() {
        return None;
    }
    digitos.parse().ok().map(|n| (n, nome))
}

/// Traduz um cabecalho `== ... ==` na zona que ele anuncia.
fn zona_do_cabecalho(linha: &str) -> Option<Zone> {
    let up = linha.to_ascii_uppercase();
    if up.contains("EXTRA") {
        Some(Zone::Extra)
    } else if up.contains("SIDE") {
        Some(Zone::Side)
    } else if up.contains("MONSTER") || up.contains("SPELL") || up.contains("TRAP") {
        Some(Zone::Main)
    } else {
        None
    }
}

fn parse_text_list(input: &str) -> Import {
    let mut entries = Vec::new();
    let mut zona_atual: Option<Zone> = None;

    for linha in input.lines() {
        let l = linha.trim();
        if l.is_empty() || l.starts_with("//") || l.starts_with('#') {
            continue;
        }
        if l.starts_with("==") {
            zona_atual = zona_do_cabecalho(l);
            continue;
        }
        if let Some((copias, nome)) = linha_de_quantidade(l) {
            entries.push(Entry {
                card: CardRef::Name(nome.to_string()),
                copies: copias,
                declared_zone: zona_atual,
            });
        }
    }

    Import {
        format: Format::TextList,
        zoning: Zoning::Declared,
        entries,
    }
}

/// Resolve a importacao contra a base, decidindo as zonas.
///
/// Esta e a etapa que precisa das cartas: so com a moldura em maos da para
/// saber o que e extra deck e conferir se os cabecalhos da origem batem.
pub fn resolve(import: &Import, db: &CardDb) -> Imported {
    let mut deck = Deck::default();
    let mut notes = Vec::new();

    // Primeiro resolve as referencias; so depois decide as zonas, porque a
    // decisao depende de ver o conjunto inteiro.
    let mut resolvidas: Vec<(CardId, Option<Zone>, bool, String)> = Vec::new();
    for e in &import.entries {
        let card = match &e.card {
            CardRef::Id(id) => match db.get(*id) {
                Some(c) => c,
                None => {
                    notes.push(Note::IdNotFound { id: *id });
                    continue;
                }
            },
            CardRef::Name(nome) => match db.get_by_name(nome) {
                Some(c) => c,
                None => {
                    notes.push(Note::NameNotFound { nome: nome.clone() });
                    continue;
                }
            },
        };
        for _ in 0..e.copies {
            resolvidas.push((
                card.id,
                e.declared_zone,
                card.belongs_to_extra_deck(),
                card.name.clone(),
            ));
        }
    }

    // As secoes da origem mentem? Basta uma carta de main declarada que seja
    // de extra deck, ou o contrario, para o conjunto todo virar suspeito.
    let secoes_mentem = import.zoning == Zoning::Declared
        && resolvidas.iter().any(|(_, declarada, e_extra, _)| {
            matches!(declarada, Some(Zone::Main)) && *e_extra
                || matches!(declarada, Some(Zone::Extra)) && !*e_extra
        });

    if secoes_mentem
        && let Some((_, _, _, nome)) = resolvidas
            .iter()
            .find(|(_, d, x, _)| matches!(d, Some(Zone::Main)) && *x)
    {
        notes.push(Note::SectionsIgnored {
            exemplo: nome.clone(),
        });
    }

    let confiar_na_origem = match import.zoning {
        Zoning::Explicit => true,
        Zoning::Declared => !secoes_mentem,
        Zoning::Absent => false,
    };

    let mut sem_zona = 0usize;

    for (id, declarada, e_extra, nome) in resolvidas {
        let zona = if confiar_na_origem {
            declarada.unwrap_or(if e_extra { Zone::Extra } else { Zone::Main })
        } else {
            // O side pode guardar carta de qualquer tipo, entao um side
            // declarado e confiavel mesmo quando o resto nao e.
            match declarada {
                Some(Zone::Side) => Zone::Side,
                _ => {
                    if !e_extra {
                        sem_zona += 1;
                    }
                    if e_extra { Zone::Extra } else { Zone::Main }
                }
            }
        };

        // Avisa quando a origem punha a carta na zona errada e foi corrigida.
        if let Some(d) = declarada
            && d != zona
            && !secoes_mentem
        {
            notes.push(Note::ZoneCorrected {
                nome,
                de: d,
                para: zona,
            });
        }

        deck.zone_mut(zona).push(id);
    }

    // O aviso vale sempre que as zonas foram inferidas e nenhum side foi
    // identificado: tanto faz se a origem nao disse nada (JSON do Tabletop)
    // ou se disse e mentiu (lista textual com tudo em MONSTER CARDS).
    if !confiar_na_origem && sem_zona > 0 && deck.side.is_empty() {
        notes.push(Note::SideIndistinguishable { cartas: sem_zona });
    }

    Imported {
        deck,
        format: import.format,
        notes,
    }
}

/// Todos os nomes citados, para quem precisa busca-los antes de resolver.
pub fn names(import: &Import) -> Vec<String> {
    let mut v: Vec<String> = import
        .entries
        .iter()
        .filter_map(|e| match &e.card {
            CardRef::Name(n) => Some(n.clone()),
            CardRef::Id(_) => None,
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Todos os passcodes citados.
pub fn ids(import: &Import) -> Vec<CardId> {
    let mut v: Vec<CardId> = import
        .entries
        .iter()
        .filter_map(|e| match &e.card {
            CardRef::Id(id) => Some(*id),
            CardRef::Name(_) => None,
        })
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Card, Frame, Supertype};

    fn carta(id: CardId, nome: &str, frame: Frame) -> Card {
        Card {
            id,
            name: nome.into(),
            supertype: if matches!(frame, Frame::Spell) {
                Supertype::Spell
            } else {
                Supertype::Monster
            },
            frame,
            desc: String::new(),
            archetype: None,
            attribute: None,
            race: None,
            level: Some(4),
            atk: Some(1000),
            def: Some(1000),
            limit: None,
        }
    }

    fn base() -> CardDb {
        [
            carta(1, "Ash Blossom & Joyous Spring", Frame::Effect),
            carta(2, "Terraforming", Frame::Spell),
            carta(3, "Chaos Angel", Frame::Synchro),
            carta(4, "Tri-Edge Master", Frame::Link),
            carta(5, "Maxx \"C\"", Frame::Effect),
        ]
        .into_iter()
        .collect()
    }

    // --- deteccao ---

    #[test]
    fn detecta_os_tres_formatos() {
        assert_eq!(detect("#main\n123\n"), Some(Format::Ydk));
        assert_eq!(detect("[\"123\",\"456\"]"), Some(Format::TabletopJson));
        assert_eq!(detect("3 Terraforming\n"), Some(Format::TextList));
    }

    #[test]
    fn entrada_vazia_ou_sem_sentido_nao_e_formato() {
        assert_eq!(detect(""), None);
        assert_eq!(detect("   \n\n"), None);
        assert_eq!(detect("isto e so uma frase solta"), None);
    }

    // --- JSON do Tabletop Simulator ---

    #[test]
    fn tabletop_ignora_a_url_e_le_os_passcodes() {
        let entrada = r#"["Exported from https://ygoprodeck.com/deck/x-751444#/","13068112","14558127","14558127"]"#;
        let imp = parse(entrada).unwrap();
        assert_eq!(imp.format, Format::TabletopJson);
        assert_eq!(imp.zoning, Zoning::Absent);
        assert_eq!(imp.total(), 3, "a URL nao pode virar carta");
        assert_eq!(ids(&imp), vec![13_068_112, 14_558_127]);
    }

    #[test]
    fn tabletop_preserva_as_copias_repetidas() {
        let imp = parse(r#"["1","1","1","2"]"#).unwrap();
        assert_eq!(imp.total(), 4);
    }

    #[test]
    fn tabletop_trata_escape_em_string() {
        // Uma origem com aspas escapadas nao pode desalinhar o leitor.
        let imp = parse(r#"["ex \"porta\" do", "42"]"#).unwrap();
        assert_eq!(ids(&imp), vec![42]);
    }

    // --- lista textual ---

    #[test]
    fn lista_textual_le_quantidade_e_nome() {
        let imp = parse("3 Ash Blossom & Joyous Spring\n1 Terraforming\n").unwrap();
        assert_eq!(imp.format, Format::TextList);
        assert_eq!(imp.total(), 4);
        assert_eq!(
            names(&imp),
            vec!["Ash Blossom & Joyous Spring", "Terraforming"]
        );
    }

    #[test]
    fn lista_textual_ignora_comentarios_e_cabecalhos() {
        let entrada = "// Yu-Gi-Oh! Deck List \n== MONSTER CARDS (3 cards) == \n3 Terraforming\n";
        let imp = parse(entrada).unwrap();
        assert_eq!(imp.entries.len(), 1);
        assert_eq!(imp.entries[0].declared_zone, Some(Zone::Main));
    }

    #[test]
    fn lista_textual_aceita_a_forma_com_x() {
        let imp = parse("3x Terraforming\n2X Chaos Angel\n").unwrap();
        assert_eq!(imp.total(), 5);
        assert_eq!(names(&imp), vec!["Chaos Angel", "Terraforming"]);
    }

    #[test]
    fn nome_que_comeca_com_digito_nao_vira_quantidade() {
        // Nao existe separador depois do numero, entao e tudo nome.
        assert_eq!(linha_de_quantidade("7"), None);
        assert_eq!(linha_de_quantidade(""), None);
    }

    #[test]
    fn cabecalho_de_cada_secao_vira_a_zona_certa() {
        assert_eq!(
            zona_do_cabecalho("== EXTRA DECK (5 cards) =="),
            Some(Zone::Extra)
        );
        assert_eq!(
            zona_do_cabecalho("== SIDE DECK (15 cards) =="),
            Some(Zone::Side)
        );
        assert_eq!(
            zona_do_cabecalho("== SPELL CARDS (9 cards) =="),
            Some(Zone::Main)
        );
        assert_eq!(zona_do_cabecalho("== ALGO ESTRANHO =="), None);
    }

    // --- resolucao de zonas ---

    #[test]
    fn extra_deck_e_deduzido_pela_moldura() {
        let imp = parse("1 Terraforming\n1 Chaos Angel\n1 Tri-Edge Master\n").unwrap();
        let r = resolve(&imp, &base());
        assert_eq!(r.deck.main, vec![2]);
        assert_eq!(r.deck.extra.len(), 2, "synchro e link vao para o extra");
    }

    #[test]
    fn secoes_mentirosas_sao_descartadas_e_avisadas() {
        // O caso real: o YGOPRODeck exporta tudo como MONSTER CARDS, inclusive
        // magicas e cartas de extra deck.
        let entrada = "== MONSTER CARDS (3 cards) ==\n1 Terraforming\n1 Chaos Angel\n1 Ash Blossom & Joyous Spring\n== EXTRA DECK (0 cards) ==\n";
        let imp = parse(entrada).unwrap();
        let r = resolve(&imp, &base());

        assert_eq!(
            r.deck.extra,
            vec![3],
            "Chaos Angel tinha que ir para o extra"
        );
        assert_eq!(r.deck.main.len(), 2);
        assert!(
            r.notes
                .iter()
                .any(|n| matches!(n, Note::SectionsIgnored { .. })),
            "o usuario precisa saber que os cabecalhos foram ignorados"
        );
    }

    #[test]
    fn secoes_honestas_sao_respeitadas() {
        let entrada = "== MONSTER CARDS (1 cards) ==\n1 Ash Blossom & Joyous Spring\n== EXTRA DECK (1 cards) ==\n1 Chaos Angel\n";
        let imp = parse(entrada).unwrap();
        let r = resolve(&imp, &base());
        assert_eq!(r.deck.main, vec![1]);
        assert_eq!(r.deck.extra, vec![3]);
        assert!(
            !r.notes
                .iter()
                .any(|n| matches!(n, Note::SectionsIgnored { .. })),
            "nao ha nada a corrigir aqui"
        );
    }

    #[test]
    fn side_declarado_e_respeitado_mesmo_com_secoes_suspeitas() {
        let entrada = "== MONSTER CARDS (2 cards) ==\n1 Terraforming\n1 Chaos Angel\n== SIDE DECK (1 cards) ==\n1 Maxx \"C\"\n";
        let imp = parse(entrada).unwrap();
        let r = resolve(&imp, &base());
        assert_eq!(r.deck.side, vec![5], "o side pode guardar qualquer coisa");
    }

    #[test]
    fn tabletop_avisa_que_nao_separa_main_de_side() {
        let imp = parse(r#"["1","2","3"]"#).unwrap();
        let r = resolve(&imp, &base());

        assert_eq!(r.deck.extra, vec![3]);
        assert_eq!(r.deck.main.len(), 2);
        assert!(r.deck.side.is_empty());
        match r
            .notes
            .iter()
            .find(|n| matches!(n, Note::SideIndistinguishable { .. }))
        {
            Some(Note::SideIndistinguishable { cartas }) => assert_eq!(*cartas, 2),
            _ => panic!("faltou o aviso sobre o side"),
        }
    }

    #[test]
    fn ydk_passa_direto_com_as_zonas_preservadas() {
        let imp = parse("#main\n1\n2\n#extra\n3\n!side\n5\n").unwrap();
        assert_eq!(imp.zoning, Zoning::Explicit);
        let r = resolve(&imp, &base());
        assert_eq!(r.deck.main, vec![1, 2]);
        assert_eq!(r.deck.extra, vec![3]);
        assert_eq!(r.deck.side, vec![5]);
        assert!(r.notes.is_empty(), "nao ha nada a avisar num .ydk");
    }

    // --- cartas ausentes ---

    #[test]
    fn nome_desconhecido_vira_aviso_e_nao_derruba_a_importacao() {
        let imp = parse("1 Terraforming\n1 Carta Que Nao Existe\n").unwrap();
        let r = resolve(&imp, &base());
        assert_eq!(r.deck.main, vec![2], "o resto do deck tem que entrar");
        assert_eq!(r.missing().len(), 1);
    }

    #[test]
    fn passcode_desconhecido_vira_aviso() {
        let imp = parse(r#"["1","99999999"]"#).unwrap();
        let r = resolve(&imp, &base());
        assert_eq!(r.deck.main, vec![1]);
        assert!(
            r.notes
                .iter()
                .any(|n| matches!(n, Note::IdNotFound { id: 99_999_999 }))
        );
    }

    #[test]
    fn nome_casa_ignorando_caixa_e_espacos() {
        let imp = parse("1 ASH BLOSSOM  &  JOYOUS SPRING\n").unwrap();
        let r = resolve(&imp, &base());
        assert_eq!(r.deck.main, vec![1]);
    }

    #[test]
    fn aspas_tipograficas_casam_com_as_ascii() {
        // O acervo exportado usa aspas curvas em parte das cartas.
        let imp = parse("1 Maxx \u{201C}C\u{201D}\n").unwrap();
        let r = resolve(&imp, &base());
        assert_eq!(r.deck.main, vec![5], "Maxx \"C\" tinha que casar");
    }

    #[test]
    fn importacao_vazia_nao_entra_em_panico() {
        assert!(parse("").is_none());
        let imp = parse("[]").unwrap();
        assert!(imp.is_empty());
        assert!(resolve(&imp, &base()).deck.is_empty());
    }

    #[test]
    fn serializa_para_json() {
        let imp = parse("3 Terraforming\n").unwrap();
        let s = serde_json::to_string(&resolve(&imp, &base())).unwrap();
        assert!(s.contains("deck"));
    }
}

#[cfg(test)]
mod tests_side {
    use super::*;
    use crate::card::{Card, Frame, Supertype};

    fn c(id: CardId, nome: &str, frame: Frame) -> Card {
        Card {
            id,
            name: nome.into(),
            supertype: if matches!(frame, Frame::Spell) {
                Supertype::Spell
            } else {
                Supertype::Monster
            },
            frame,
            desc: String::new(),
            archetype: None,
            attribute: None,
            race: None,
            level: Some(4),
            atk: Some(0),
            def: Some(0),
            limit: None,
        }
    }

    /// O caso que o deck real do YGOPRODeck expos: a lista textual poe tudo em
    /// MONSTER CARDS, entao nem as zonas nem o side sao confiaveis. Avisar so
    /// no JSON do Tabletop deixava este caso passar calado.
    #[test]
    fn secoes_mentirosas_tambem_avisam_sobre_o_side() {
        let db: CardDb = [
            c(1, "Terraforming", Frame::Spell),
            c(2, "Chaos Angel", Frame::Synchro),
        ]
        .into_iter()
        .collect();

        let entrada = "== MONSTER CARDS (2 cards) ==\n1 Terraforming\n1 Chaos Angel\n== EXTRA DECK (0 cards) ==\n";
        let r = resolve(&parse(entrada).unwrap(), &db);

        assert!(
            r.notes
                .iter()
                .any(|n| matches!(n, Note::SideIndistinguishable { .. })),
            "com as secoes desacreditadas, o side tambem fica indistinguivel"
        );
    }

    /// Mas quando a origem acertou as secoes, nao ha o que avisar.
    #[test]
    fn secoes_honestas_nao_geram_aviso_de_side() {
        let db: CardDb = [c(1, "Terraforming", Frame::Spell)].into_iter().collect();
        let entrada = "== SPELL CARDS (1 cards) ==\n1 Terraforming\n";
        let r = resolve(&parse(entrada).unwrap(), &db);
        assert!(r.notes.is_empty(), "nada foi inferido, nada a avisar");
    }
}
