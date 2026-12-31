//! Parser da linguagem de condicoes de combo.
//!
//! Traduz texto como
//!
//! ```text
//! (starter >= 1 AND brick <= 2) OR (prosperity >= 1 AND engine >= 2)
//! ```
//!
//! na AST de [`crate::condition::Condition`], e de volta com [`to_string`].
//!
//! # Por que uma DSL
//!
//! A AST e otima para avaliar e pessima para escrever a mao. Quem monta um
//! teste de combo quer digitar uma linha, nao aninhar `Box` e `Vec`. A sintaxe
//! textual tambem e o que acaba guardado num arquivo de configuracao ou vindo
//! de um campo de formulario na web.
//!
//! # Decisoes
//!
//! - **Escrito a mao** (lexer + descida recursiva). A gramatica cabe em uma
//!   tela; puxar `pest`/`nom` so para isso custaria tempo de compilacao e uma
//!   dependencia a mais num crate que tambem vai para WASM.
//! - **Erro proprio.** [`ParseError`] vive aqui e nao em [`crate::error`]
//!   porque so o parser produz esses erros e todos carregam posicao — misturar
//!   com `CoreError`, que e sobre deck e estatistica, polui os dois.
//! - **Posicao em todo erro.** A mensagem e metade do valor do modulo: um
//!   editor precisa saber *onde* sublinhar.
//! - **Palavras-chave insensiveis a caixa.** `AND`, `and` e `And` sao a mesma
//!   coisa. O preco e que `and`, `or`, `not` e `always` nao podem ser nomes de
//!   grupo; nenhum arquetipo se chama assim.
//! - **Operadores achatados.** `a AND b AND c` vira um unico `All` com tres
//!   filhos, nao `All(All(a, b), c)`. A avaliacao e a mesma e a arvore fica
//!   menor; [`to_string`] respeita isso e so poe parenteses onde a precedencia
//!   exige.
//!
//! # Gramatica
//!
//! ```text
//! or     := and ( ("OR" | "||") and )*
//! and    := not ( ("AND" | "&&") not )*
//! not    := ("NOT" | "!") not | primary
//! primary:= "(" or ")" | "ALWAYS" | IDENT CMP NUMBER
//! CMP    := ">=" | "<=" | "=="
//! IDENT  := (letra | "_") (letra | digito | "_")*
//! ```

use crate::condition::{CmpOp, Condition};
use thiserror::Error;

/// Profundidade maxima de aninhamento.
///
/// A descida recursiva gasta pilha por nivel; sem limite, uma entrada como
/// `((((((...` derruba o processo em vez de devolver erro. Qualquer condicao
/// que uma pessoa escreva fica muito abaixo disso.
const MAX_DEPTH: usize = 64;

/// Falhas ao interpretar o texto de uma condicao.
///
/// Todas as variantes com `pos` apontam o offset em bytes dentro da entrada
/// original, pronto para destacar a coluna no editor.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseError {
    #[error("entrada vazia: esperava uma condicao, por exemplo \"starter >= 1\"")]
    EmptyInput,

    #[error("caractere inesperado {ch:?} na posicao {pos}")]
    UnexpectedChar { pos: usize, ch: char },

    #[error("operador incompleto {raw:?} na posicao {pos}: {hint}")]
    IncompleteOperator {
        pos: usize,
        raw: String,
        hint: &'static str,
    },

    #[error("numero invalido {raw:?} na posicao {pos}: {reason}")]
    InvalidNumber {
        pos: usize,
        raw: String,
        reason: &'static str,
    },

    #[error("esperava {expected} na posicao {pos}, encontrei {found}")]
    Expected {
        pos: usize,
        expected: &'static str,
        found: String,
    },

    #[error("sobrou texto na posicao {pos}: encontrei {found}")]
    TrailingInput { pos: usize, found: String },

    #[error("aninhamento profundo demais na posicao {pos} (limite de {limit} niveis)")]
    TooDeep { pos: usize, limit: usize },
}

impl ParseError {
    /// Onde o erro acontece, em bytes a partir do inicio da entrada.
    ///
    /// `None` so para a entrada vazia, que nao tem posicao significativa.
    pub const fn position(&self) -> Option<usize> {
        match self {
            Self::EmptyInput => None,
            Self::UnexpectedChar { pos, .. }
            | Self::IncompleteOperator { pos, .. }
            | Self::InvalidNumber { pos, .. }
            | Self::Expected { pos, .. }
            | Self::TrailingInput { pos, .. }
            | Self::TooDeep { pos, .. } => Some(*pos),
        }
    }
}

// --------------------------------------------------------------------------
// Lexer
// --------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Ident(String),
    Num(usize),
    Cmp(CmpOp),
    And,
    Or,
    Not,
    Always,
    LParen,
    RParen,
    Eof,
}

impl Tok {
    /// Como o token aparece numa mensagem de erro, ja entre aspas quando faz
    /// sentido. E o que diferencia "encontrei 'AND'" de "syntax error".
    fn describe(&self) -> String {
        match self {
            Self::Ident(s) => format!("o grupo '{s}'"),
            Self::Num(n) => format!("o numero {n}"),
            Self::Cmp(op) => format!("'{}'", op.symbol()),
            Self::And => "'AND'".to_string(),
            Self::Or => "'OR'".to_string(),
            Self::Not => "'NOT'".to_string(),
            Self::Always => "'ALWAYS'".to_string(),
            Self::LParen => "'('".to_string(),
            Self::RParen => "')'".to_string(),
            Self::Eof => "o fim da entrada".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
struct Spanned {
    tok: Tok,
    pos: usize,
}

fn lex(input: &str) -> Result<Vec<Spanned>, ParseError> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let start = i;
        let b = bytes[i];

        // Espaco em branco nao significa nada, nem mesmo quebra de linha: uma
        // condicao longa pode ser quebrada em varias linhas no arquivo.
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        let tok = match b {
            b'(' => {
                i += 1;
                Tok::LParen
            }
            b')' => {
                i += 1;
                Tok::RParen
            }
            b'>' | b'<' | b'=' => {
                let expected_pair = match b {
                    b'>' => Tok::Cmp(CmpOp::AtLeast),
                    b'<' => Tok::Cmp(CmpOp::AtMost),
                    _ => Tok::Cmp(CmpOp::Exactly),
                };
                if bytes.get(i + 1) == Some(&b'=') {
                    i += 2;
                    expected_pair
                } else {
                    return Err(ParseError::IncompleteOperator {
                        pos: start,
                        raw: (b as char).to_string(),
                        hint: "os operadores de comparacao sao >=, <= e ==",
                    });
                }
            }
            b'&' | b'|' => {
                if bytes.get(i + 1) == Some(&b) {
                    i += 2;
                    if b == b'&' { Tok::And } else { Tok::Or }
                } else {
                    return Err(ParseError::IncompleteOperator {
                        pos: start,
                        raw: (b as char).to_string(),
                        hint: "os operadores logicos sao && e ||, ou AND e OR",
                    });
                }
            }
            b'!' => {
                // '!=' e o engano mais provavel de quem vem de outra sintaxe;
                // vale uma mensagem dedicada em vez de "'!' seguido de erro".
                if bytes.get(i + 1) == Some(&b'=') {
                    return Err(ParseError::IncompleteOperator {
                        pos: start,
                        raw: "!=".to_string(),
                        hint: "nao existe '!='; escreva NOT grupo == n",
                    });
                }
                i += 1;
                Tok::Not
            }
            b'0'..=b'9' => {
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let raw = &input[start..i];
                match raw.parse::<usize>() {
                    Ok(n) => Tok::Num(n),
                    Err(_) => {
                        return Err(ParseError::InvalidNumber {
                            pos: start,
                            raw: raw.to_string(),
                            reason: "grande demais para uma contagem de cartas",
                        });
                    }
                }
            }
            b'_' | b'a'..=b'z' | b'A'..=b'Z' => {
                while i < bytes.len() && (bytes[i] == b'_' || bytes[i].is_ascii_alphanumeric()) {
                    i += 1;
                }
                let raw = &input[start..i];
                match raw.to_ascii_lowercase().as_str() {
                    "and" => Tok::And,
                    "or" => Tok::Or,
                    "not" => Tok::Not,
                    "always" => Tok::Always,
                    _ => Tok::Ident(raw.to_string()),
                }
            }
            _ => {
                // Pega o caractere inteiro, nao o byte: acento ou emoji na
                // entrada deve aparecer legivel na mensagem.
                let ch = input[start..].chars().next().unwrap_or('\u{fffd}');
                return Err(ParseError::UnexpectedChar { pos: start, ch });
            }
        };

        out.push(Spanned { tok, pos: start });
    }

    out.push(Spanned {
        tok: Tok::Eof,
        pos: input.len(),
    });
    Ok(out)
}

// --------------------------------------------------------------------------
// Parser
// --------------------------------------------------------------------------

#[derive(Debug)]
struct Parser<'a> {
    toks: &'a [Spanned],
    i: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> &Spanned {
        // O lexer sempre termina com Eof, entao o indice nunca passa do fim.
        &self.toks[self.i.min(self.toks.len() - 1)]
    }

    fn bump(&mut self) -> Spanned {
        let s = self.peek().clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        s
    }

    fn eat(&mut self, want: &Tok) -> bool {
        if &self.peek().tok == want {
            self.bump();
            true
        } else {
            false
        }
    }

    fn error_here(&self, expected: &'static str) -> ParseError {
        let s = self.peek();
        ParseError::Expected {
            pos: s.pos,
            expected,
            found: s.tok.describe(),
        }
    }

    /// `or := and ( OR and )*`
    fn parse_or(&mut self) -> Result<Condition, ParseError> {
        let first = self.parse_and()?;
        let mut terms = vec![first];
        while self.eat(&Tok::Or) {
            terms.push(self.parse_and()?);
        }
        Ok(if terms.len() == 1 {
            // Nao embrulhar o caso unico: `starter >= 1` deve dar um `Count`,
            // nao um `Any` de um elemento.
            terms.remove(0)
        } else {
            Condition::Any(terms)
        })
    }

    /// `and := not ( AND not )*`
    fn parse_and(&mut self) -> Result<Condition, ParseError> {
        let first = self.parse_not()?;
        let mut terms = vec![first];
        while self.eat(&Tok::And) {
            terms.push(self.parse_not()?);
        }
        Ok(if terms.len() == 1 {
            terms.remove(0)
        } else {
            Condition::All(terms)
        })
    }

    /// `not := NOT not | primary`
    fn parse_not(&mut self) -> Result<Condition, ParseError> {
        if self.eat(&Tok::Not) {
            // Recursao em `not` e nao em `primary`: `NOT NOT x` e valido.
            return Ok(Condition::Not(Box::new(self.parse_not()?)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Condition, ParseError> {
        let s = self.peek().clone();
        match s.tok {
            Tok::LParen => {
                if self.depth + 1 > MAX_DEPTH {
                    return Err(ParseError::TooDeep {
                        pos: s.pos,
                        limit: MAX_DEPTH,
                    });
                }
                self.bump();
                self.depth += 1;
                let inner = self.parse_or()?;
                self.depth -= 1;
                if !self.eat(&Tok::RParen) {
                    return Err(self.error_here("')' para fechar o parentese"));
                }
                Ok(inner)
            }
            Tok::Always => {
                self.bump();
                Ok(Condition::Always)
            }
            Tok::Ident(name) => {
                self.bump();
                let op = match self.peek().tok {
                    Tok::Cmp(op) => {
                        self.bump();
                        op
                    }
                    _ => return Err(self.error_here("um operador de comparacao (>=, <= ou ==)")),
                };
                let n = match self.peek().tok {
                    Tok::Num(n) => {
                        self.bump();
                        n
                    }
                    _ => return Err(self.error_here("um numero")),
                };
                Ok(Condition::Count { group: name, op, n })
            }
            _ => Err(self.error_here("uma condicao (nome de grupo, 'NOT', 'ALWAYS' ou '(')")),
        }
    }
}

/// Interpreta o texto de uma condicao de combo.
///
/// # Exemplo
///
/// ```
/// use ygo_core::{Condition, dsl};
///
/// let c = dsl::parse("starter >= 1 AND brick <= 2")?;
/// assert_eq!(
///     c,
///     Condition::All(vec![
///         Condition::at_least("starter", 1),
///         Condition::at_most("brick", 2),
///     ])
/// );
/// # Ok::<(), dsl::ParseError>(())
/// ```
pub fn parse(input: &str) -> Result<Condition, ParseError> {
    let toks = lex(input)?;
    if toks.len() == 1 {
        // So o Eof: a entrada era vazia ou so espaco.
        return Err(ParseError::EmptyInput);
    }

    let mut p = Parser {
        toks: &toks,
        i: 0,
        depth: 0,
    };
    let cond = p.parse_or()?;

    let rest = p.peek();
    if rest.tok != Tok::Eof {
        return Err(ParseError::TrailingInput {
            pos: rest.pos,
            found: rest.tok.describe(),
        });
    }
    Ok(cond)
}

// --------------------------------------------------------------------------
// Serializacao de volta para texto
// --------------------------------------------------------------------------

const P_OR: u8 = 1;
const P_AND: u8 = 2;
const P_NOT: u8 = 3;
const P_ATOM: u8 = 4;

/// Com que forca o no se segura sem parenteses.
///
/// Listas de um elemento herdam a forca do filho porque sao impressas como o
/// proprio filho.
fn prec(c: &Condition) -> u8 {
    match c {
        Condition::Always | Condition::Count { .. } => P_ATOM,
        Condition::Not(_) => P_NOT,
        Condition::All(cs) => match cs.len() {
            0 => P_ATOM, // imprime "ALWAYS"
            1 => prec(&cs[0]),
            _ => P_AND,
        },
        Condition::Any(cs) => match cs.len() {
            0 => P_NOT, // imprime "NOT ALWAYS"
            1 => prec(&cs[0]),
            _ => P_OR,
        },
    }
}

fn write_cond(c: &Condition, min: u8, out: &mut String) {
    if prec(c) < min {
        out.push('(');
        write_bare(c, out);
        out.push(')');
    } else {
        write_bare(c, out);
    }
}

fn write_list(cs: &[Condition], sep: &str, child_min: u8, out: &mut String) {
    for (k, c) in cs.iter().enumerate() {
        if k > 0 {
            out.push_str(sep);
        }
        write_cond(c, child_min, out);
    }
}

fn write_bare(c: &Condition, out: &mut String) {
    match c {
        Condition::Always => out.push_str("ALWAYS"),
        Condition::Count { group, op, n } => {
            out.push_str(group);
            out.push(' ');
            out.push_str(op.symbol());
            out.push(' ');
            out.push_str(&n.to_string());
        }
        Condition::All(cs) => match cs.as_slice() {
            // `All` vazio e verdadeiro, como na avaliacao.
            [] => out.push_str("ALWAYS"),
            [only] => write_bare(only, out),
            // `child_min` um acima da propria precedencia: um `All` dentro de
            // outro ganha parenteses, para o texto voltar a mesma arvore.
            _ => write_list(cs, " AND ", P_AND + 1, out),
        },
        Condition::Any(cs) => match cs.as_slice() {
            // `Any` vazio e falso, e nao ha literal falso na sintaxe.
            [] => out.push_str("NOT ALWAYS"),
            [only] => write_bare(only, out),
            _ => write_list(cs, " OR ", P_OR + 1, out),
        },
        Condition::Not(inner) => {
            out.push_str("NOT ");
            // `P_NOT` e nao `P_NOT + 1`: `NOT NOT x` dispensa parenteses.
            write_cond(inner, P_NOT, out);
        }
    }
}

/// Escreve a condicao na sintaxe textual, com parenteses so onde a precedencia
/// exige.
///
/// E o inverso de [`parse`] para toda arvore em forma canonica: `parse` nunca
/// produz `All`/`Any` com zero ou um filho, e para as que produz vale
/// `parse(&to_string(&c)) == Ok(c)`. Arvores montadas a mao com listas
/// degeneradas sao impressas de forma equivalente, nao identica — `All(vec![])`
/// vira `ALWAYS` e `Any(vec![x])` vira so `x`.
///
/// O nome do grupo sai como esta guardado. Quem monta a AST a mao com um nome
/// que a gramatica nao aceita (com espaco, ou igual a uma palavra-chave) gera
/// texto que nao volta a ser interpretado.
///
/// # Exemplo
///
/// ```
/// use ygo_core::{Condition, dsl};
///
/// let c = Condition::at_least("starter", 1).or(Condition::at_most("brick", 2));
/// assert_eq!(dsl::to_string(&c), "starter >= 1 OR brick <= 2");
/// ```
pub fn to_string(c: &Condition) -> String {
    let mut out = String::new();
    write_cond(c, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Condition {
        parse(s).expect("deveria interpretar")
    }

    fn err(s: &str) -> ParseError {
        parse(s).expect_err("deveria falhar")
    }

    // ---------------- caminho feliz ----------------

    #[test]
    fn comparacao_simples_vira_um_count() {
        assert_eq!(p("starter >= 1"), Condition::at_least("starter", 1));
    }

    #[test]
    fn os_tres_operadores_mapeiam_para_cmpop() {
        assert_eq!(p("a >= 1"), Condition::at_least("a", 1));
        assert_eq!(p("a <= 2"), Condition::at_most("a", 2));
        assert_eq!(p("a == 3"), Condition::exactly("a", 3));
    }

    #[test]
    fn nome_de_grupo_aceita_underscore_e_digitos() {
        assert_eq!(p("_engine_2 >= 10"), Condition::at_least("_engine_2", 10));
    }

    #[test]
    fn espacos_sao_irrelevantes() {
        let esperado = Condition::at_least("starter", 1);
        assert_eq!(p("starter>=1"), esperado);
        assert_eq!(p("   starter   >=   1   "), esperado);
        assert_eq!(p("starter\n>=\t1"), esperado);
    }

    #[test]
    fn and_e_or_simples() {
        assert_eq!(
            p("a >= 1 AND b >= 1"),
            Condition::All(vec![
                Condition::at_least("a", 1),
                Condition::at_least("b", 1)
            ])
        );
        assert_eq!(
            p("a >= 1 OR b >= 1"),
            Condition::Any(vec![
                Condition::at_least("a", 1),
                Condition::at_least("b", 1)
            ])
        );
    }

    #[test]
    fn not_nega_a_comparacao() {
        assert_eq!(
            p("NOT handtrap >= 1"),
            Condition::at_least("handtrap", 1).negate()
        );
    }

    #[test]
    fn always_e_uma_condicao_valida() {
        assert_eq!(p("ALWAYS"), Condition::Always);
        assert_eq!(p("always"), Condition::Always);
    }

    // ---------------- precedencia ----------------

    #[test]
    fn precedencia_de_and_e_mais_forte_que_or() {
        assert_eq!(
            p("a >= 1 OR b >= 1 AND c >= 1"),
            Condition::Any(vec![
                Condition::at_least("a", 1),
                Condition::All(vec![
                    Condition::at_least("b", 1),
                    Condition::at_least("c", 1)
                ]),
            ])
        );
    }

    #[test]
    fn precedencia_de_not_e_mais_forte_que_and() {
        assert_eq!(
            p("NOT a >= 1 AND b >= 1"),
            Condition::All(vec![
                Condition::at_least("a", 1).negate(),
                Condition::at_least("b", 1),
            ])
        );
    }

    #[test]
    fn parenteses_vencem_a_precedencia() {
        assert_eq!(
            p("(a >= 1 OR b >= 1) AND c >= 1"),
            Condition::All(vec![
                Condition::Any(vec![
                    Condition::at_least("a", 1),
                    Condition::at_least("b", 1)
                ]),
                Condition::at_least("c", 1),
            ])
        );
        assert_eq!(
            p("NOT (a >= 1 AND b >= 1)"),
            Condition::All(vec![
                Condition::at_least("a", 1),
                Condition::at_least("b", 1)
            ])
            .negate()
        );
    }

    #[test]
    fn cadeia_de_and_vira_uma_lista_unica_e_nao_aninhada() {
        assert_eq!(
            p("a >= 1 AND b >= 1 AND c >= 1"),
            Condition::All(vec![
                Condition::at_least("a", 1),
                Condition::at_least("b", 1),
                Condition::at_least("c", 1),
            ])
        );
    }

    #[test]
    fn cadeia_de_or_vira_uma_lista_unica_e_nao_aninhada() {
        assert_eq!(
            p("a >= 1 OR b >= 1 OR c >= 1"),
            Condition::Any(vec![
                Condition::at_least("a", 1),
                Condition::at_least("b", 1),
                Condition::at_least("c", 1),
            ])
        );
    }

    #[test]
    fn not_duplo_e_aceito() {
        assert_eq!(
            p("NOT NOT a >= 1"),
            Condition::at_least("a", 1).negate().negate()
        );
    }

    #[test]
    fn simbolos_equivalem_as_palavras_chave() {
        assert_eq!(p("a >= 1 && b >= 1"), p("a >= 1 AND b >= 1"));
        assert_eq!(p("a >= 1 || b >= 1"), p("a >= 1 OR b >= 1"));
        assert_eq!(p("!a >= 1"), p("NOT a >= 1"));
    }

    #[test]
    fn palavras_chave_sao_insensiveis_a_caixa() {
        assert_eq!(p("a >= 1 and not b >= 1"), p("a >= 1 AND NOT b >= 1"));
        assert_eq!(p("a >= 1 Or b >= 1"), p("a >= 1 OR b >= 1"));
    }

    #[test]
    fn o_exemplo_completo_da_especificacao() {
        assert_eq!(
            p("(starter >= 1 AND brick <= 2) OR (prosperity >= 1 AND engine >= 2)"),
            Condition::Any(vec![
                Condition::All(vec![
                    Condition::at_least("starter", 1),
                    Condition::at_most("brick", 2),
                ]),
                Condition::All(vec![
                    Condition::at_least("prosperity", 1),
                    Condition::at_least("engine", 2),
                ]),
            ])
        );
    }

    // ---------------- erros ----------------

    #[test]
    fn entrada_vazia_ou_so_espaco_e_erro() {
        assert_eq!(err(""), ParseError::EmptyInput);
        assert_eq!(err("   \n\t "), ParseError::EmptyInput);
        assert_eq!(ParseError::EmptyInput.position(), None);
    }

    #[test]
    fn falta_de_operador_de_comparacao_cita_o_que_encontrou() {
        let e = err("starter AND b >= 1");
        assert_eq!(
            e,
            ParseError::Expected {
                pos: 8,
                expected: "um operador de comparacao (>=, <= ou ==)",
                found: "'AND'".to_string(),
            }
        );
        assert_eq!(
            e.to_string(),
            "esperava um operador de comparacao (>=, <= ou ==) na posicao 8, encontrei 'AND'"
        );
    }

    #[test]
    fn falta_de_numero_depois_do_operador() {
        let e = err("starter >= b");
        assert_eq!(e.position(), Some(11));
        assert!(e.to_string().contains("esperava um numero"), "{e}");
        assert!(e.to_string().contains("o grupo 'b'"), "{e}");
    }

    #[test]
    fn parentese_nao_fechado() {
        let e = err("(a >= 1 AND b >= 1");
        assert_eq!(
            e,
            ParseError::Expected {
                pos: 18,
                expected: "')' para fechar o parentese",
                found: "o fim da entrada".to_string(),
            }
        );
    }

    #[test]
    fn parentese_sobrando_vira_texto_excedente() {
        assert_eq!(
            err("a >= 1)"),
            ParseError::TrailingInput {
                pos: 6,
                found: "')'".to_string(),
            }
        );
    }

    #[test]
    fn operando_faltando_depois_do_and() {
        let e = err("a >= 1 AND");
        assert_eq!(e.position(), Some(10));
        assert!(e.to_string().contains("uma condicao"), "{e}");
    }

    #[test]
    fn caractere_desconhecido_reporta_a_posicao_em_bytes() {
        assert_eq!(
            err("a >= 1 # b >= 1"),
            ParseError::UnexpectedChar { pos: 7, ch: '#' }
        );
    }

    #[test]
    fn caractere_nao_ascii_aparece_inteiro_na_mensagem() {
        let e = err("a >= 1 ✓");
        assert_eq!(e, ParseError::UnexpectedChar { pos: 7, ch: '✓' });
    }

    #[test]
    fn maior_sozinho_sugere_os_operadores_certos() {
        let e = err("a > 1");
        assert_eq!(
            e,
            ParseError::IncompleteOperator {
                pos: 2,
                raw: ">".to_string(),
                hint: "os operadores de comparacao sao >=, <= e ==",
            }
        );
    }

    #[test]
    fn igual_sozinho_tambem_e_operador_incompleto() {
        assert_eq!(err("a = 1").position(), Some(2));
    }

    #[test]
    fn e_comercial_solitario_e_erro() {
        let e = err("a >= 1 & b >= 1");
        assert_eq!(e.position(), Some(7));
        assert!(e.to_string().contains("&& e ||"), "{e}");
    }

    #[test]
    fn diferente_tem_mensagem_dedicada() {
        let e = err("a != 1");
        assert_eq!(
            e,
            ParseError::IncompleteOperator {
                pos: 2,
                raw: "!=".to_string(),
                hint: "nao existe '!='; escreva NOT grupo == n",
            }
        );
    }

    #[test]
    fn numero_grande_demais_e_recusado_com_o_texto_original() {
        let e = err("a >= 999999999999999999999999999999");
        assert_eq!(e.position(), Some(5));
        assert!(e.to_string().contains("grande demais"), "{e}");
    }

    #[test]
    fn aninhamento_profundo_demais_vira_erro_e_nao_estouro_de_pilha() {
        let fundo = format!(
            "{}a >= 1{}",
            "(".repeat(MAX_DEPTH + 5),
            ")".repeat(MAX_DEPTH + 5)
        );
        let e = err(&fundo);
        assert_eq!(
            e,
            ParseError::TooDeep {
                pos: MAX_DEPTH,
                limit: MAX_DEPTH,
            }
        );
    }

    #[test]
    fn aninhamento_no_limite_ainda_passa() {
        let ok = format!("{}a >= 1{}", "(".repeat(MAX_DEPTH), ")".repeat(MAX_DEPTH));
        assert_eq!(p(&ok), Condition::at_least("a", 1));
    }

    // ---------------- to_string ----------------

    #[test]
    fn to_string_omite_parenteses_desnecessarios() {
        let c = Condition::Any(vec![
            Condition::at_least("a", 1),
            Condition::All(vec![
                Condition::at_least("b", 1),
                Condition::at_most("c", 2),
            ]),
        ]);
        assert_eq!(to_string(&c), "a >= 1 OR b >= 1 AND c <= 2");
    }

    #[test]
    fn to_string_poe_parenteses_onde_a_precedencia_exige() {
        let c = Condition::All(vec![
            Condition::Any(vec![
                Condition::at_least("a", 1),
                Condition::at_least("b", 1),
            ]),
            Condition::at_least("c", 1),
        ]);
        assert_eq!(to_string(&c), "(a >= 1 OR b >= 1) AND c >= 1");

        let n = Condition::All(vec![
            Condition::at_least("a", 1),
            Condition::at_least("b", 1),
        ])
        .negate();
        assert_eq!(to_string(&n), "NOT (a >= 1 AND b >= 1)");
    }

    #[test]
    fn to_string_nao_poe_parenteses_em_not_encadeado() {
        let c = Condition::at_least("a", 1).negate().negate();
        assert_eq!(to_string(&c), "NOT NOT a >= 1");
    }

    #[test]
    fn to_string_separa_niveis_iguais_para_preservar_a_arvore() {
        let c = Condition::All(vec![
            Condition::All(vec![
                Condition::at_least("a", 1),
                Condition::at_least("b", 1),
            ]),
            Condition::at_least("c", 1),
        ]);
        assert_eq!(to_string(&c), "(a >= 1 AND b >= 1) AND c >= 1");
        assert_eq!(parse(&to_string(&c)).unwrap(), c);
    }

    #[test]
    fn to_string_de_listas_degeneradas_e_equivalente_e_nao_identico() {
        assert_eq!(to_string(&Condition::All(vec![])), "ALWAYS");
        assert_eq!(to_string(&Condition::Any(vec![])), "NOT ALWAYS");
        assert_eq!(
            to_string(&Condition::Any(vec![Condition::at_least("a", 1)])),
            "a >= 1"
        );
    }

    #[test]
    fn round_trip_da_ast_para_texto_e_de_volta() {
        let casos = vec![
            Condition::Always,
            Condition::at_least("starter", 1),
            Condition::at_most("brick", 2),
            Condition::exactly("handtrap", 3),
            Condition::at_least("a", 1).negate(),
            Condition::at_least("a", 1).negate().negate(),
            Condition::All(vec![
                Condition::at_least("a", 1),
                Condition::at_most("b", 2),
                Condition::exactly("c", 0),
            ]),
            Condition::Any(vec![
                Condition::at_least("a", 1),
                Condition::All(vec![
                    Condition::at_least("b", 1),
                    Condition::at_most("c", 2),
                ]),
            ]),
            Condition::All(vec![
                Condition::Any(vec![
                    Condition::at_least("a", 1),
                    Condition::at_least("b", 1),
                ]),
                Condition::at_least("c", 1).negate(),
            ]),
            Condition::Not(Box::new(Condition::Any(vec![
                Condition::All(vec![Condition::at_least("x_1", 9), Condition::Always]),
                Condition::at_most("y", 0),
            ]))),
        ];

        for c in casos {
            let texto = to_string(&c);
            assert_eq!(parse(&texto), Ok(c.clone()), "falhou em {texto:?}");
        }
    }

    #[test]
    fn round_trip_do_texto_para_ast_e_de_volta() {
        let casos = [
            "starter >= 1",
            "ALWAYS",
            "NOT handtrap >= 1",
            "starter == 2",
            "a >= 1 AND b <= 2 AND c == 0",
            "a >= 1 OR b >= 1 AND c >= 1",
            "(a >= 1 OR b >= 1) AND c >= 1",
            "NOT (a >= 1 OR b >= 1)",
        ];

        for texto in casos {
            let ast = p(texto);
            assert_eq!(to_string(&ast), texto, "texto canonico mudou");
            assert_eq!(parse(&to_string(&ast)), Ok(ast), "falhou em {texto:?}");
        }
    }

    #[test]
    fn parenteses_redundantes_somem_na_volta_mas_a_arvore_e_a_mesma() {
        // O exemplo da especificacao: os parenteses so repetem a precedencia
        // natural, entao o texto canonico sai sem eles.
        let texto = "(starter >= 1 AND brick <= 2) OR (prosperity >= 1 AND engine >= 2)";
        let ast = p(texto);
        assert_eq!(
            to_string(&ast),
            "starter >= 1 AND brick <= 2 OR prosperity >= 1 AND engine >= 2"
        );
        assert_eq!(parse(&to_string(&ast)), Ok(ast));
    }

    #[test]
    fn texto_normalizado_e_estavel_mesmo_com_formatacao_baguncada() {
        let bagunceado = "  ( a>=1&&b<=2 )||!c==0  ";
        let ast = p(bagunceado);
        assert_eq!(to_string(&ast), "a >= 1 AND b <= 2 OR NOT c == 0");
        assert_eq!(parse(&to_string(&ast)), Ok(ast));
    }
}
