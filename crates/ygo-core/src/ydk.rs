//! Leitura e escrita do formato `.ydk` (EDOPro / YGOPro).
//!
//! O formato e uma lista de passcodes separada por marcadores de secao:
//!
//! ```text
//! #created by alguem
//! #main
//! 14558127
//! 14558127
//! #extra
//! 86066372
//! !side
//! 14532163
//! ```
//!
//! Linhas iniciadas por `#` que nao sejam `#main`/`#extra` sao comentarios.
//! O side deck usa `!` por motivos historicos do formato.

use crate::card::CardId;
use crate::deck::{Deck, Zone};
use crate::error::{CoreError, Result};

/// Interpreta o conteudo de um arquivo `.ydk`.
///
/// Tolerante a `\r\n`, linhas em branco e comentarios; estrito quanto a
/// passcodes malformados, que viram erro com o numero da linha.
pub fn parse(input: &str) -> Result<Deck> {
    let mut deck = Deck::default();
    let mut current: Option<Zone> = None;

    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();

        if line.is_empty() {
            continue;
        }

        if let Some(rest) = line.strip_prefix('#') {
            match rest.trim().to_ascii_lowercase().as_str() {
                "main" => current = Some(Zone::Main),
                "extra" => current = Some(Zone::Extra),
                // Qualquer outro `#` e comentario: "#created by ...".
                _ => {}
            }
            continue;
        }

        if let Some(rest) = line.strip_prefix('!') {
            if rest.trim().eq_ignore_ascii_case("side") {
                current = Some(Zone::Side);
                continue;
            }
            return Err(CoreError::UnknownSection {
                line: line_no,
                raw: line.to_string(),
            });
        }

        let id: CardId = line.parse().map_err(|_| CoreError::InvalidPasscode {
            line: line_no,
            raw: line.to_string(),
        })?;

        let zone = current.ok_or(CoreError::CardOutsideSection { line: line_no })?;
        deck.zone_mut(zone).push(id);
    }

    Ok(deck)
}

/// Serializa um deck de volta para `.ydk`.
///
/// Faz ida e volta com [`parse`]: `parse(&to_ydk(&d))? == d`.
pub fn to_ydk(deck: &Deck) -> String {
    let mut out = String::from("#created by analisador-deck\n#main\n");
    for id in &deck.main {
        out.push_str(&id.to_string());
        out.push('\n');
    }
    out.push_str("#extra\n");
    for id in &deck.extra {
        out.push_str(&id.to_string());
        out.push('\n');
    }
    out.push_str("!side\n");
    for id in &deck.side {
        out.push_str(&id.to_string());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "#created by alguem\n#main\n14558127\n14558127\n23434538\n#extra\n86066372\n!side\n14532163\n";

    #[test]
    fn le_as_tres_secoes() {
        let deck = parse(SAMPLE).unwrap();
        assert_eq!(deck.main, vec![14558127, 14558127, 23434538]);
        assert_eq!(deck.extra, vec![86066372]);
        assert_eq!(deck.side, vec![14532163]);
    }

    #[test]
    fn preserva_copias_repetidas() {
        let deck = parse(SAMPLE).unwrap();
        assert_eq!(deck.copies_in_main(14558127), 2);
        assert_eq!(deck.copies_in_main(23434538), 1);
    }

    #[test]
    fn tolera_crlf_linhas_vazias_e_comentarios() {
        let input = "#created by x\r\n\r\n#main\r\n14558127\r\n\r\n#extra\r\n#este e um comentario\r\n86066372\r\n";
        let deck = parse(input).unwrap();
        assert_eq!(deck.main, vec![14558127]);
        assert_eq!(deck.extra, vec![86066372]);
    }

    #[test]
    fn secao_aceita_maiusculas() {
        let deck = parse("#MAIN\n14558127\n!SIDE\n99999999\n").unwrap();
        assert_eq!(deck.main, vec![14558127]);
        assert_eq!(deck.side, vec![99999999]);
    }

    #[test]
    fn passcode_invalido_reporta_a_linha() {
        let err = parse("#main\n14558127\nnao-e-numero\n").unwrap_err();
        assert_eq!(
            err,
            CoreError::InvalidPasscode {
                line: 3,
                raw: "nao-e-numero".into()
            }
        );
    }

    #[test]
    fn carta_antes_de_qualquer_secao_e_erro() {
        let err = parse("14558127\n#main\n").unwrap_err();
        assert_eq!(err, CoreError::CardOutsideSection { line: 1 });
    }

    #[test]
    fn marcador_de_exclamacao_desconhecido_e_erro() {
        let err = parse("#main\n!outra\n").unwrap_err();
        assert!(matches!(err, CoreError::UnknownSection { line: 2, .. }));
    }

    #[test]
    fn deck_vazio_e_valido() {
        assert_eq!(parse("").unwrap(), Deck::default());
    }

    #[test]
    fn ida_e_volta_preserva_o_deck() {
        let deck = parse(SAMPLE).unwrap();
        assert_eq!(parse(&to_ydk(&deck)).unwrap(), deck);
    }
}
